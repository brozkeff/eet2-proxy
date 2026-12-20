use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use der::oid::ObjectIdentifier;
use ring::digest::{SHA256, digest};
use rustls_pki_types::{CertificateDer, UnixTime, pem::PemObject};
use serde::Serialize;
use ua_cryptography_xml_c14n::{Algorithm, DocumentText, canonicalize, roxmltree::Node};
use uuid::{Uuid, Variant, Version};
use x509_parser::{
    certificate::X509Certificate, extensions::ParsedExtension, parse_x509_certificate,
    x509::X509Name,
};

const SOAP: &str = "http://schemas.xmlsoap.org/soap/envelope/";
const EET: &str = "http://fs.gov.cz/eet/schema/v4";
const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const WSU: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd";
const WSSE: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd";
const BINARY: &str = "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary";
const X509_V3: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-x509-token-profile-1.0#X509v3";
const RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
const SHA256_URI: &str = "http://www.w3.org/2001/04/xmlenc#sha256";

#[derive(Debug, Serialize)]
pub(crate) struct Receipt {
    pub(crate) status: &'static str,
    pub(crate) message_uuid: Uuid,
    pub(crate) pok: Option<String>,
    pub(crate) eet_code: Option<i16>,
    pub(crate) eet_message: Option<String>,
    pub(crate) test: bool,
    pub(crate) warnings: Vec<Warning>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Warning {
    pub(crate) code: i16,
    pub(crate) message: String,
}

pub(crate) struct ReceiptTrust {
    roots: Vec<CertificateDer<'static>>,
    intermediates: Vec<CertificateDer<'static>>,
}

impl ReceiptTrust {
    pub(crate) fn from_pem(pem: &str) -> Result<Self> {
        let mut trust = Self {
            roots: Vec::new(),
            intermediates: Vec::new(),
        };
        for der in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let der = der.context("Invalid EET acknowledgement trust PEM")?;
            let certificate = parse_certificate(&der)?;
            ensure!(
                certificate.is_ca(),
                "EET acknowledgement trust PEM contains a non-CA certificate"
            );
            if certificate.issuer() == certificate.subject() {
                webpki::anchor_from_trusted_cert(&der)
                    .context("Invalid EET acknowledgement CA root")?;
                trust.roots.push(der);
            } else {
                trust.intermediates.push(der);
            }
        }
        ensure!(
            !trust.roots.is_empty(),
            "EET acknowledgement trust PEM contains no CA roots"
        );
        Ok(trust)
    }
}

pub(crate) fn parse(
    xml: &str,
    expected_uuid: Uuid,
    verification: bool,
    playground: bool,
    trust: &ReceiptTrust,
) -> Result<Receipt> {
    parse_at(
        xml,
        expected_uuid,
        verification,
        playground,
        trust,
        UnixTime::now(),
    )
}

fn parse_at(
    xml: &str,
    expected_uuid: Uuid,
    verification: bool,
    playground: bool,
    trust: &ReceiptTrust,
    now: UnixTime,
) -> Result<Receipt> {
    let source = DocumentText::decode(xml.as_bytes()).context("Invalid EET response encoding")?;
    let document = source.parse().context("Invalid EET response XML")?;
    let envelope = document.root_element();
    ensure!(
        envelope.has_tag_name((SOAP, "Envelope")),
        "Expected SOAP Envelope"
    );
    let (header, body) = match elements(envelope)?.as_slice() {
        [body] => (None, *body),
        [header, body] if header.has_tag_name((SOAP, "Header")) => (Some(*header), *body),
        _ => bail!("Unexpected SOAP Envelope children"),
    };
    ensure!(body.has_tag_name((SOAP, "Body")), "Expected SOAP Body");
    let payload = only_element(body)?;
    ensure!(
        !payload.has_tag_name((SOAP, "Fault")),
        "EET returned a SOAP Fault"
    );
    ensure!(
        payload.has_tag_name((EET, "Odpoved")),
        "Expected EET Odpoved"
    );

    let fields = elements(payload)?;
    let [message, outcome, warnings @ ..] = fields.as_slice() else {
        bail!("Incomplete EET response");
    };
    ensure!(
        message.has_tag_name((EET, "Hlavicka")),
        "Expected EET Hlavicka"
    );
    ensure!(
        elements(*message)?.is_empty(),
        "Unexpected EET Hlavicka content"
    );
    let echoed_uuid = message
        .attribute("uuid_zpravy")
        .map(parse_uuid)
        .transpose()?;
    ensure!(
        echoed_uuid.is_none_or(|uuid| uuid == expected_uuid),
        "EET response UUID does not match the submitted message"
    );
    let test = match outcome.attribute("test") {
        Some("true" | "1") => true,
        None | Some("false" | "0") => false,
        Some(_) => bail!("Invalid EET response test flag"),
    };
    ensure!(
        test == playground,
        "EET response environment does not match the target"
    );
    ensure!(warnings.len() <= 10, "Too many EET warnings");
    let warnings = warnings
        .iter()
        .map(|&warning| {
            ensure!(
                warning.has_tag_name((EET, "Varovani")),
                "Unexpected EET response element"
            );
            Ok(Warning {
                code: code(warning, "kod_varov", 1)?,
                message: content(warning)?.trim().to_owned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let mut receipt = Receipt {
        status: "accepted",
        message_uuid: expected_uuid,
        pok: None,
        eet_code: None,
        eet_message: None,
        test,
        warnings,
    };
    if outcome.has_tag_name((EET, "Potvrzeni")) {
        ensure!(
            !verification,
            "EET acknowledgement received in verification mode"
        );
        ensure!(
            echoed_uuid.is_some(),
            "EET acknowledgement lacks a message UUID"
        );
        ensure!(
            message
                .attribute("dat_prij")
                .is_some_and(|date| !date.trim().is_empty()),
            "EET acknowledgement lacks a receipt timestamp"
        );
        ensure!(
            elements(*outcome)?.is_empty(),
            "Unexpected EET Potvrzeni content"
        );
        let pok = attribute(*outcome, "pok")?;
        validate_pok(pok, playground)?;
        let header = header.context("EET acknowledgement lacks a SOAP Header")?;
        verify_acknowledgement(header, body, playground, trust, now)?;
        receipt.pok = Some(pok.to_owned());
    } else {
        ensure!(
            outcome.has_tag_name((EET, "Chyba")),
            "Expected EET Potvrzeni or Chyba"
        );
        if let Some(header) = header {
            ensure!(
                elements(header)?.is_empty(),
                "Unexpected EET error SOAP Header"
            );
        }
        let code = code(*outcome, "kod", -999)?;
        if code == 0 {
            ensure!(
                verification,
                "EET verification success received in operational mode"
            );
            ensure!(
                echoed_uuid.is_some(),
                "EET verification response lacks a message UUID"
            );
            receipt.status = "verified";
        } else {
            ensure!(
                receipt.warnings.is_empty(),
                "EET rejection contains warnings"
            );
            receipt.status = "rejected";
        }
        receipt.eet_code = Some(code);
        receipt.eet_message = Some(content(*outcome)?.trim().to_owned());
    }
    Ok(receipt)
}

fn parse_uuid(value: &str) -> Result<Uuid> {
    ensure!(value.len() == 36, "Invalid EET UUID length");
    let uuid = Uuid::parse_str(value).context("Invalid EET UUID")?;
    ensure!(
        uuid.get_variant() == Variant::RFC4122 && (1..=5).contains(&uuid.get_version_num()),
        "Invalid EET UUID variant or version"
    );
    Ok(uuid)
}

fn validate_pok(pok: &str, playground: bool) -> Result<()> {
    let (uuid, device) = pok.rsplit_once('-').context("Invalid EET POK")?;
    ensure!(
        parse_uuid(uuid)?.get_version() == Some(Version::Random),
        "Invalid EET POK UUID"
    );
    ensure!(
        device.len() == 2 && device.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid EET POK device identifier"
    );
    ensure!(
        device.eq_ignore_ascii_case("ff") == playground,
        "EET POK does not match the target environment"
    );
    Ok(())
}

fn elements<'a, 'input>(node: Node<'a, 'input>) -> Result<Vec<Node<'a, 'input>>> {
    ensure!(
        !node.children().any(
            |child| child.is_text() && child.text().is_some_and(|text| !text.trim().is_empty())
        ),
        "Unexpected text in XML element {}",
        node.tag_name().name()
    );
    Ok(node.children().filter(Node::is_element).collect())
}

fn only_element<'a, 'input>(node: Node<'a, 'input>) -> Result<Node<'a, 'input>> {
    let children = elements(node)?;
    ensure!(
        children.len() == 1,
        "Expected one child of XML element {}",
        node.tag_name().name()
    );
    Ok(children[0])
}

fn children<'a, 'input, const N: usize>(
    node: Node<'a, 'input>,
    names: [(&str, &str); N],
) -> Result<[Node<'a, 'input>; N]> {
    let children: [Node<'a, 'input>; N] = elements(node)?.try_into().map_err(|_| {
        anyhow::anyhow!(
            "Unexpected children of XML element {}",
            node.tag_name().name()
        )
    })?;
    for (child, name) in children.iter().zip(names) {
        ensure!(child.has_tag_name(name), "Expected XML element {}", name.1);
    }
    Ok(children)
}

fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name)
        .with_context(|| format!("Missing {name} on XML element {}", node.tag_name().name()))
}

fn content(node: Node<'_, '_>) -> Result<String> {
    ensure!(
        !node.children().any(|child| child.is_element()),
        "Unexpected nested content in XML element {}",
        node.tag_name().name()
    );
    Ok(node
        .children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect())
}

fn code(node: Node<'_, '_>, name: &str, minimum: i16) -> Result<i16> {
    let code: i16 = attribute(node, name)?
        .trim()
        .parse()
        .context("Invalid EET code")?;
    ensure!(
        (minimum..=999).contains(&code),
        "EET code outside allowed range"
    );
    Ok(code)
}

fn require_algorithm(node: Node<'_, '_>, uri: &str) -> Result<()> {
    ensure!(
        attribute(node, "Algorithm")? == uri,
        "Unexpected XML signature algorithm"
    );
    Ok(())
}

fn exclusive_canonical_form(node: Node<'_, '_>, method: Node<'_, '_>) -> Result<Vec<u8>> {
    let algorithm = Algorithm::Exclusive;
    require_algorithm(method, algorithm.uri())?;
    let parameters = elements(method)?;
    let prefixes = match parameters.as_slice() {
        [] => Vec::new(),
        [prefixes] if prefixes.has_tag_name((algorithm.uri(), "InclusiveNamespaces")) => {
            ensure!(
                elements(*prefixes)?.is_empty(),
                "Invalid InclusiveNamespaces content"
            );
            attribute(*prefixes, "PrefixList")?
                .split_ascii_whitespace()
                .collect()
        }
        _ => bail!("Unexpected XML canonicalization parameters"),
    };
    Ok(canonicalize(node, algorithm, &prefixes, None))
}

fn decode_base64(node: Node<'_, '_>) -> Result<Vec<u8>> {
    let value = content(node)?;
    let compact: Vec<u8> = value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    STANDARD
        .decode(compact)
        .context("Invalid Base64 in EET acknowledgement signature")
}

fn verify_reference(reference: Node<'_, '_>, target: Node<'_, '_>) -> Result<()> {
    let id = target
        .attribute((WSU, "Id"))
        .context("Missing WS-Security Id on referenced element")?;
    ensure!(
        !id.is_empty()
            && reference
                .attribute("URI")
                .and_then(|uri| uri.strip_prefix('#'))
                == Some(id),
        "WS-Security reference does not identify the expected element"
    );
    let matching_ids = target
        .document()
        .descendants()
        .filter(Node::is_element)
        .flat_map(|node| node.attributes())
        .filter(|attr| attr.name().eq_ignore_ascii_case("id") && attr.value() == id)
        .count();
    ensure!(matching_ids == 1, "Ambiguous WS-Security Id");
    Ok(())
}

fn verify_acknowledgement(
    header: Node<'_, '_>,
    body: Node<'_, '_>,
    playground: bool,
    trust: &ReceiptTrust,
    now: UnixTime,
) -> Result<()> {
    let [security] = children(header, [(WSSE, "Security")])?;
    let [token, signature] =
        children(security, [(WSSE, "BinarySecurityToken"), (DS, "Signature")])?;
    ensure!(
        token.attribute("EncodingType") == Some(BINARY)
            && token.attribute("ValueType") == Some(X509_V3),
        "Expected a Base64-encoded X.509 v3 WS-Security token"
    );
    let [signed_info, signature_value, key_info] = children(
        signature,
        [(DS, "SignedInfo"), (DS, "SignatureValue"), (DS, "KeyInfo")],
    )?;
    let [canonicalization, signature_method, reference] = children(
        signed_info,
        [
            (DS, "CanonicalizationMethod"),
            (DS, "SignatureMethod"),
            (DS, "Reference"),
        ],
    )?;
    require_algorithm(signature_method, RSA_SHA256)?;
    ensure!(
        elements(signature_method)?.is_empty(),
        "Unexpected signature method parameters"
    );
    verify_reference(reference, body)?;
    let [transforms, digest_method, digest_value] = children(
        reference,
        [
            (DS, "Transforms"),
            (DS, "DigestMethod"),
            (DS, "DigestValue"),
        ],
    )?;
    let [transform] = children(transforms, [(DS, "Transform")])?;
    require_algorithm(digest_method, SHA256_URI)?;
    ensure!(
        elements(digest_method)?.is_empty(),
        "Unexpected digest method parameters"
    );
    let body_bytes = exclusive_canonical_form(body, transform)?;
    ensure!(
        digest(&SHA256, &body_bytes).as_ref() == decode_base64(digest_value)?,
        "EET acknowledgement Body digest mismatch"
    );
    let [token_reference] = children(key_info, [(WSSE, "SecurityTokenReference")])?;
    let [reference] = children(token_reference, [(WSSE, "Reference")])?;
    ensure!(
        reference.attribute("ValueType") == Some(X509_V3) && elements(reference)?.is_empty(),
        "Invalid X.509 token reference"
    );
    verify_reference(reference, token)?;
    let der = CertificateDer::from(decode_base64(token)?);
    let signed_bytes = exclusive_canonical_form(signed_info, canonicalization)?;
    let signature = decode_base64(signature_value)?;
    verify_signer(&der, &signed_bytes, &signature, playground, trust, now)
}

fn parse_certificate(der: &[u8]) -> Result<X509Certificate<'_>> {
    let (remainder, certificate) = parse_x509_certificate(der)
        .map_err(|error| anyhow::anyhow!("Invalid EET acknowledgement certificate: {error}"))?;
    ensure!(
        remainder.is_empty(),
        "Trailing data in EET acknowledgement certificate"
    );
    Ok(certificate)
}

fn name_matches(name: &X509Name<'_>, oid: &str, value: &str) -> bool {
    let mut attributes = name
        .iter_attributes()
        .filter(|attribute| attribute.attr_type().to_id_string() == oid);
    attributes
        .next()
        .and_then(|attribute| attribute.as_str().ok())
        == Some(value)
        && attributes.next().is_none()
}

fn verify_signer(
    der: &CertificateDer<'_>,
    signed_bytes: &[u8],
    signature: &[u8],
    playground: bool,
    trust: &ReceiptTrust,
    now: UnixTime,
) -> Result<()> {
    let certificate = parse_certificate(der.as_ref())?;
    let expected_cn = if playground {
        "NEOSTRE - playground prostredi EET"
    } else {
        "Spolecne technicke zarizeni spravce dane EET"
    };
    let subject = certificate.subject();
    ensure!(
        name_matches(subject, "2.5.4.3", expected_cn)
            && name_matches(subject, "2.5.4.97", "NTRCZ-72080043")
            && name_matches(subject, "2.5.4.10", "Generální finanční ředitelství")
            && name_matches(subject, "2.5.4.6", "CZ"),
        "EET acknowledgement signer identity does not match the target environment"
    );
    let issuer = certificate.issuer();
    ensure!(
        name_matches(issuer, "2.5.4.3", "I.CA Public CA/RSA 06/2022")
            && name_matches(issuer, "2.5.4.97", "NTRCZ-26439395")
            && name_matches(issuer, "2.5.4.10", "První certifikační autorita, a.s.")
            && name_matches(issuer, "2.5.4.6", "CZ"),
        "Unexpected EET acknowledgement signer issuer"
    );
    // The production certificate profile also documents its subject serial number.
    if !playground {
        ensure!(
            name_matches(subject, "2.5.4.5", "ICA - 1275857"),
            "Unexpected EET production signer subject serial number"
        );
    }
    ensure!(
        certificate.extensions().iter().any(|extension| matches!(
            extension.parsed_extension(),
            ParsedExtension::CertificatePolicies(policies) if policies.iter().any(|policy|
                policy.policy_id.to_id_string() == "1.3.6.1.4.1.23624.10.1.71.1.1")
        )),
        "Missing EET acknowledgement certificate policy"
    );
    ensure!(
        certificate
            .key_usage()?
            .is_some_and(|usage| usage.value.digital_signature()),
        "EET acknowledgement certificate lacks digital signature usage"
    );

    let anchors = trust
        .roots
        .iter()
        .map(webpki::anchor_from_trusted_cert)
        .collect::<Result<Vec<_>, _>>()
        .context("Invalid EET acknowledgement CA root")?;
    let signer =
        webpki::EndEntityCert::try_from(der).context("Invalid EET acknowledgement signer")?;
    signer
        .verify_for_usage(
            webpki::ALL_VERIFICATION_ALGS,
            &anchors,
            &trust.intermediates,
            now,
            EetSigning,
            None,
            None,
        )
        .context("Untrusted EET acknowledgement signer certificate")?;
    signer
        .verify_signature(
            webpki::ring::RSA_PKCS1_2048_8192_SHA256,
            signed_bytes,
            signature,
        )
        .context("Invalid EET acknowledgement XML signature")
}

struct EetSigning;

impl webpki::ExtendedKeyUsageValidator for EetSigning {
    #[allow(deprecated)] // webpki does not expose a constructor for RequiredEkuNotFoundContext.
    fn validate(&self, usages: webpki::KeyPurposeIdIter<'_, '_>) -> Result<(), webpki::Error> {
        const ANY: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.37.0");
        const DOCUMENT: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.36");
        const ICA_DOCUMENT: ObjectIdentifier =
            ObjectIdentifier::new_unwrap("1.3.6.1.4.1.311.10.3.12");
        const CLIENT: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.2");
        const EMAIL: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.4");
        let mut email = false;
        let mut client_auth = false;
        let mut count = 0;
        let mut document_signing = false;
        for usage in usages {
            let usage = usage?;
            let matches =
                |oid: &ObjectIdentifier| usage == webpki::KeyPurposeId::new(oid.as_bytes());
            count += 1;
            document_signing |= matches(&ANY) || matches(&DOCUMENT) || matches(&ICA_DOCUMENT);
            client_auth |= matches(&CLIENT);
            email |= matches(&EMAIL);
        }
        // The live EET signer uses this commercial I.CA profile. Its subject,
        // issuer, EET certificate policy and digital signature usage are required above.
        if count == 0 || document_signing || (count == 2 && client_auth && email) {
            Ok(())
        } else {
            Err(webpki::Error::RequiredEkuNotFound)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "123e4567-e89b-42d3-a456-426655440000";

    fn soap(body: &str) -> String {
        format!(
            r#"<s:Envelope xmlns:s="{SOAP}" xmlns:e="{EET}"><s:Body>{body}</s:Body></s:Envelope>"#
        )
    }

    fn trust() -> ReceiptTrust {
        ReceiptTrust {
            roots: Vec::new(),
            intermediates: Vec::new(),
        }
    }

    fn receipt(xml: &str, verification: bool, playground: bool) -> Result<Receipt> {
        parse(
            xml,
            Uuid::parse_str(UUID).unwrap(),
            verification,
            playground,
            &trust(),
        )
    }

    #[test]
    fn verification_success_requires_matching_uuid_mode_and_environment() {
        let xml = soap(&format!(
            r#"<e:Odpoved><e:Hlavicka uuid_zpravy="{UUID}"/><e:Chyba kod="0" test="1">Verified</e:Chyba><e:Varovani kod_varov="1">Warning</e:Varovani></e:Odpoved>"#
        ));
        let result = receipt(&xml, true, true).unwrap();
        assert_eq!(result.status, "verified");
        assert_eq!(result.message_uuid.to_string(), UUID);
        assert!(result.test);
        assert_eq!(result.eet_code, Some(0));
        assert_eq!(result.eet_message.as_deref(), Some("Verified"));
        assert_eq!(result.warnings[0].code, 1);
        assert_eq!(result.warnings[0].message, "Warning");
        assert!(receipt(&xml, false, true).is_err());
        assert!(receipt(&xml, true, false).is_err());
        assert!(
            receipt(
                &xml.replace(UUID, "00000000-0000-4000-8000-000000000000"),
                true,
                true
            )
            .is_err()
        );
        assert!(
            receipt(
                &xml.replace(&format!(r#" uuid_zpravy="{UUID}""#), ""),
                true,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn rejection_accepts_missing_echo_but_rejects_an_ambiguous_result() {
        let xml = soap(
            r#"<e:Odpoved><e:Hlavicka/><e:Chyba kod="-1">Try again later</e:Chyba></e:Odpoved>"#,
        );
        let result = receipt(&xml, false, false).unwrap();
        assert_eq!(result.status, "rejected");
        assert_eq!(result.message_uuid.to_string(), UUID);
        assert_eq!(result.eet_code, Some(-1));
        assert!(result.pok.is_none());
        assert!(
            receipt(
                &xml.replace(
                    "</e:Odpoved>",
                    r#"<e:Chyba kod="1">Second result</e:Chyba></e:Odpoved>"#
                ),
                false,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn unsigned_acknowledgement_is_rejected() {
        let xml = soap(&format!(
            r#"<e:Odpoved><e:Hlavicka uuid_zpravy="{UUID}" dat_prij="2027-03-04T18:25:21+01:00"/><e:Potvrzeni pok="987a6be5-6af5-44f3-b4fc-987654321000-02"/></e:Odpoved>"#
        ));
        let error = receipt(&xml, false, false).unwrap_err();
        assert!(error.to_string().contains("SOAP Header"));
    }

    #[test]
    fn verifies_playground_acknowledgement_and_rejects_altered_pok() {
        let xml = include_str!("../tests/fixtures/playground-acknowledgement.xml");
        let source = DocumentText::decode(xml.as_bytes()).unwrap();
        let document = source.parse().unwrap();
        let header = document
            .descendants()
            .find(|node| node.has_tag_name((EET, "Hlavicka")))
            .unwrap();
        let uuid = parse_uuid(header.attribute("uuid_zpravy").unwrap()).unwrap();
        let date = time::OffsetDateTime::parse(
            header.attribute("dat_prij").unwrap(),
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        let now = UnixTime::since_unix_epoch(std::time::Duration::from_secs(
            date.unix_timestamp().try_into().unwrap(),
        ));
        let trust = ReceiptTrust::from_pem(crate::RECEIPT_CA).unwrap();
        let accepted = parse_at(xml, uuid, false, true, &trust, now).unwrap();
        assert_eq!(accepted.status, "accepted");
        let changed = xml.replace(
            accepted.pok.unwrap().as_str(),
            "123e4567-e89b-42d3-a456-426655440000-ff",
        );
        let error = parse_at(&changed, uuid, false, true, &trust, now).unwrap_err();
        assert!(error.to_string().contains("Body digest mismatch"));
    }

    #[test]
    fn rejects_dtd_wrong_namespace_and_fault() {
        let body = r#"<e:Odpoved><e:Hlavicka/><e:Chyba kod="7">Rejected</e:Chyba></e:Odpoved>"#;
        for xml in [
            format!("<!DOCTYPE s:Envelope>{}", soap(body)),
            soap(body).replace(EET, "urn:not-eet"),
            soap("<s:Fault><faultstring>Fault</faultstring></s:Fault>"),
        ] {
            assert!(receipt(&xml, false, false).is_err());
        }
    }

    #[test]
    fn ws_security_reference_must_point_to_the_expected_unique_id() {
        let source = DocumentText::decode(
            format!(
                r##"<r xmlns:u="{WSU}"><ref URI="#id"/><body u:Id="id"/><other Id="id"/></r>"##
            )
            .as_bytes(),
        )
        .unwrap();
        let document = source.parse().unwrap();
        let reference = document
            .descendants()
            .find(|node| node.has_tag_name("ref"))
            .unwrap();
        let body = document
            .descendants()
            .find(|node| node.has_tag_name("body"))
            .unwrap();
        let error = verify_reference(reference, body).unwrap_err();
        assert!(error.to_string().contains("Ambiguous"));
    }
}
