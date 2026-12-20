---
status: Accepted
date: 2026-12-20
responsible: Martin Malec
accountable: Martin Malec
---
# Remote Access

## Context and Problem Statement

Cash registers on other computers need secure access to the proxy over a
local network or the internet. Operators need to rotate credentials without
interrupting clients and may restrict access by source address. The host
firewall remains the primary network boundary. Certificate issuance and
renewal also require a reachable validation path.

## Considered Options

1. Implement inbound TLS and certificate management in the proxy.
2. Terminate HTTPS at Apache and forward requests to a loopback listener.

## Decision Outcome

Use Apache for HTTPS termination and certificate management, including ACME,
and forward requests to the proxy over loopback. Remote clients use HTTPS.
Start the backend with `--behind-proxy`, which requires a loopback listener
and a configured token file. All known routes require a bearer token when a
token file is configured. Local development may omit the token file, and the
existing direct-listener mode remains available.

The token file contains one token per line and is read for requests. Operators
can atomically replace it with a file containing both old and new tokens,
move clients to the new token, then replace it again without the old token.
An unreadable or invalid token file fails closed.

Apache overwrites `X-Real-IP` with its immediate peer address. In reverse
proxy mode the backend can use that trusted header to enforce an optional
IP address and CIDR allowlist. It does not trust a client-supplied forwarding
chain. This provides an additional application-level restriction alongside
the host firewall and bearer authentication.

Run the backend under a dedicated unprivileged user, with examples for
systemd and SysV init. The loopback interface and local host are part of the
trust boundary. Other local processes able to reach the backend can send
headers directly, so host access and secret file permissions matter.

### Consequences

Operators maintain Apache, certificates, the firewall, and private token files.
ACME HTTP validation requires access to its challenge path when used.
The [outbound EET TLS policy](0001%20Cryptography%20and%20TLS.md) remains
separate from inbound HTTPS. The [helper clients](0004%20Helper%20Clients.md)
need a bearer token for their health and information requests when
authentication is enabled.
