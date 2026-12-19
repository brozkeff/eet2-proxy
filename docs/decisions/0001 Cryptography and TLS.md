---
status: Accepted
date: 2026-12-19
responsible: Project maintainers
accountable: Project maintainers
---
# Cryptography and TLS

## Context and Problem Statement

The official Playground credentials use RC2-40 and 3DES in PKCS#12. Both EET
endpoints negotiate TLS 1.3 with AES-GCM. The proxy also signs SOAP bodies
and verifies the tax authority's signed acknowledgements.

## Considered Options

1. Import PKCS#12 with p12-keystore and use rustls with ring for network
   transport and the SOAP signature.
2. Build OpenSSL or wolfSSL into each target binary and use it for all
   cryptographic operations.

## Decision Outcome

Use the Rust libraries. The PKCS#12 importer covers both observed archive
ciphers and modern archives. Rustls uses only TLS 1.2 or 1.3 with AES-GCM.
Ring also supplies RSA-SHA256 for the SOAP adapter.

### Consequences

The legacy algorithms are used only when opening a local credential file.
The proxy bundles the two taxpayer issuing certificates from the [EET
downloads](https://eet.gov.cz/cs/pro-vyvojare/dokumenty-ke-stazeni) and the
[separate I.CA chain](https://www.ica.cz/en/root-certificates) for signing
acknowledgements. Certificate renewals can require an update to those
bundles or the expected signing profile.
