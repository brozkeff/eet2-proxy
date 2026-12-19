---
status: Accepted
date: 2026-12-19
responsible: Project maintainers
accountable: Project maintainers
---
# API and Retries

## Context and Problem Statement

A cash register needs a way to submit sales without implementing SOAP or
handling signing credentials. A lost response leaves the sale outcome
uncertain.

## Considered Options

1. Use synchronous JSON-RPC and leave sale records and retries with the
   cash register.
2. Add a durable queue and expose submission and status operations.

## Decision Outcome

Use synchronous JSON-RPC. An existing cash register already has the sale
record and can decide when to retry. The proxy returns the EET outcome
when available and reports an unknown outcome when the receipt is lost
or cannot be verified.

### Consequences

A retry preserves the sale data and sets `first_submission` to false.
The proxy creates a fresh message UUID. Operators deploy one instance
per signing certificate and EET environment.
