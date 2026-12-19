use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use der::Decode;
use p12_keystore::{KeyStore, KeyStoreEntry, Pkcs12ImportPolicy};
use ring::{digest, rand::SystemRandom, rsa::KeyPair, signature};
use ua_cryptography_xml_c14n::{Algorithm, canonicalize, roxmltree::Document};
use uuid::Uuid;
use x509_parser::{parse_x509_certificate, pem::parse_x509_pem};

use crate::sale;

pub(crate) const SOAP: &str = "http://schemas.xmlsoap.org/soap/envelope/";
pub(crate) const SECURITY: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd";
pub(crate) const UTILITY: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd";
pub(crate) const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const CANONICALIZATION: &str = "http://www.w3.org/2001/10/xml-exc-c14n#";
const RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
const SHA256: &str = "http://www.w3.org/2001/04/xmlenc#sha256";
const X509_V3: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-x509-token-profile-1.0#X509v3";
const BASE64_BINARY: &str = "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary";

pub(crate) struct Signer {
    key: KeyPair,
    certificate: String,
    pub eic: String,
}

impl Signer {
    pub(crate) fn import(archive: &[u8], password: &str, issuer_pem: &str) -> Result<Self> {
        let container = pkcs12::Pfx::from_der(archive).context("invalid PKCS#12 container")?;
        ensure!(
            container.mac_data.is_some(),
            "PKCS#12 container must have a MAC"
        );
        let store = KeyStore::from_pkcs12(archive, password, Pkcs12ImportPolicy::Strict)
            .map_err(|_| anyhow::anyhow!("could not authenticate or import PKCS#12 credentials"))?;
        let mut identities = store.entries().filter_map(|(_, entry)| match entry {
            KeyStoreEntry::PrivateKeyChain(chain) => Some(chain),
            _ => None,
        });
        let chain = identities
            .next()
            .context("PKCS#12 must contain a certificate and private key")?;
        ensure!(
            identities.next().is_none(),
            "PKCS#12 must contain exactly one signing identity"
        );
        let key = KeyPair::from_pkcs8(chain.key().as_der())
            .map_err(|_| anyhow::anyhow!("unsupported RSA signing key"))?;
        let cert_der = chain
            .certs()
            .first()
            .context("missing signing certificate")?
            .as_der();
        let (_, cert) = parse_x509_certificate(cert_der)
            .map_err(|_| anyhow::anyhow!("invalid signing certificate"))?;
        ensure!(
            cert.validity().is_valid(),
            "signing certificate is not currently valid"
        );
        ensure!(
            cert.key_usage()?
                .is_some_and(|usage| usage.value.digital_signature()),
            "signing certificate does not allow digital signatures"
        );
        ensure!(
            cert.public_key().subject_public_key.data.as_ref() == key.public().as_ref(),
            "private key does not match the signing certificate"
        );
        let (_, issuer_pem) = parse_x509_pem(issuer_pem.as_bytes())
            .map_err(|_| anyhow::anyhow!("invalid bundled taxpayer certificate authority"))?;
        let issuer = issuer_pem
            .parse_x509()
            .context("invalid taxpayer certificate authority")?;
        ensure!(
            issuer.validity().is_valid() && cert.issuer() == issuer.subject(),
            "signing certificate issuer does not match the configured EET environment"
        );
        cert.verify_signature(Some(issuer.public_key()))
            .context("signing certificate is not signed by the configured EET issuer")?;

        let eic = cert
            .subject()
            .iter_common_name()
            .next()
            .context("certificate has no taxpayer identification")?
            .as_str()?;
        ensure!(
            sale::valid_eic(eic),
            "certificate has an invalid taxpayer identification"
        );
        Ok(Self {
            key,
            certificate: STANDARD.encode(cert_der),
            eic: eic.to_owned(),
        })
    }

    pub(crate) fn envelope(&self, sale: &str, uuid: Uuid) -> Result<String> {
        let body = format!("<soap:Body wsu:Id=\"Body-{uuid}\">{sale}</soap:Body>");
        let unsigned = envelope("", &body);
        let document = Document::parse(&unsigned)?;
        let body_node = document
            .root_element()
            .first_element_child()
            .context("missing SOAP body")?;
        let canonical_body = canonicalize(body_node, Algorithm::Exclusive, &[], None);
        let digest = STANDARD.encode(digest::digest(&digest::SHA256, &canonical_body));

        let info = format!(
            concat!(
                "<ds:SignedInfo>",
                "<ds:CanonicalizationMethod Algorithm=\"{c14n}\"/>",
                "<ds:SignatureMethod Algorithm=\"{rsa}\"/>",
                "<ds:Reference URI=\"#Body-{id}\">",
                "<ds:Transforms><ds:Transform Algorithm=\"{c14n}\"/></ds:Transforms>",
                "<ds:DigestMethod Algorithm=\"{sha256}\"/>",
                "<ds:DigestValue>{digest}</ds:DigestValue>",
                "</ds:Reference></ds:SignedInfo>"
            ),
            c14n = CANONICALIZATION,
            rsa = RSA_SHA256,
            id = uuid,
            sha256 = SHA256,
            digest = digest
        );

        let unsigned = envelope(&format!("<soap:Header>{info}</soap:Header>"), &body);
        let document = Document::parse(&unsigned)?;
        let info_node = document
            .descendants()
            .find(|node| node.has_tag_name((DS, "SignedInfo")))
            .context("missing XML signature metadata")?;
        let canonical_info = canonicalize(info_node, Algorithm::Exclusive, &[], None);
        let mut signature_bytes = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &signature::RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                &canonical_info,
                &mut signature_bytes,
            )
            .map_err(|_| anyhow::anyhow!("could not sign SOAP body"))?;
        let header = format!(
            concat!(
                "<soap:Header><wsse:Security soap:mustUnderstand=\"1\">",
                "<wsse:BinarySecurityToken EncodingType=\"{b64}\" ValueType=\"{x509}\" wsu:Id=\"X509-{id}\">{cert}</wsse:BinarySecurityToken>",
                "<ds:Signature>{info}<ds:SignatureValue>{sig}</ds:SignatureValue>",
                "<ds:KeyInfo><wsse:SecurityTokenReference>",
                "<wsse:Reference URI=\"#X509-{id}\" ValueType=\"{x509}\"/>",
                "</wsse:SecurityTokenReference></ds:KeyInfo>",
                "</ds:Signature></wsse:Security></soap:Header>"
            ),
            b64 = BASE64_BINARY,
            x509 = X509_V3,
            id = uuid,
            cert = self.certificate,
            info = info,
            sig = STANDARD.encode(signature_bytes)
        );
        Ok(envelope(&header, &body))
    }
}

fn envelope(header: &str, body: &str) -> String {
    format!(
        concat!(
            "<soap:Envelope xmlns:soap=\"{soap}\" xmlns:eet=\"{eet}\" xmlns:wsu=\"{wsu}\" ",
            "xmlns:wsse=\"{wsse}\" xmlns:ds=\"{ds}\">{header}{body}</soap:Envelope>"
        ),
        soap = SOAP,
        eet = sale::NS,
        wsu = UTILITY,
        wsse = SECURITY,
        ds = DS,
        header = header,
        body = body
    )
}
