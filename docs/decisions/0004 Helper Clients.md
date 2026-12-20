---
status: Accepted
date: 2026-12-20
responsible: Project maintainers
accountable: Project maintainers
---
# Helper Clients

## Context and Problem Statement

Operators setting up a proxy need to check that it has loaded the
intended certificate and can communicate with EET. Raw JSON-RPC is
straightforward for integrations, but a manual check means looking up
the taxpayer EIČ and DIS+ unit, assembling a receipt, and choosing
between verification and registration on every call.

## Considered Options

1. Publish shell and JSON examples for manual use.
2. Add certificate setup and client commands to the Rust binary.
3. Ship optional Python helpers that use the proxy's existing API.

## Decision Outcome

Use two optional Python scripts with inline uv metadata. The setup
script reads the EIČ from the PKCS#12 bundle using the configured
password file. The operator supplies the unit ID because DIS+ assigns
it separately and one certificate can serve multiple units. Save both
values under `[client]` in the same private TOML so the operator sets
them once. Setup preserves the rest of the configuration and skips
the write when the saved settings already match.

The client uses one code path for receipt validation and JSON-RPC
across command-line, terminal, and Tkinter use. An amount alone
calls `eet.verify`, which lets operators check the full signing and
transport path without registering a sale. Registration requires
an explicit `--submit` flag or confirmation in an interactive
interface. The client probes `/healthz` and uses `/info` to report
the running version and environment when the endpoint is available.

### Consequences

The client needs only the Python standard library. The graphical
interface requires Tkinter and setup uses two dependencies for
PKCS#12 and TOML editing. Keeping those dependencies in the helper
scripts preserves the [standalone proxy release](0003%20Builds%20and%20Releases.md).
The Rust proxy handles EET signing and receipt validation under its
[existing trust policy](0001%20Cryptography%20and%20TLS.md).

The helpers are for operator checks. The production integration owns
receipt storage and retry decisions under the [JSON-RPC contract](0002%20API%20and%20Retries.md).
A lost response can leave the outcome unknown. The helper prints the
submission data so the operator can preserve it for reconciliation.
