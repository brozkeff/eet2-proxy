# ORO POS EET integration

The integration is in planning. The read-only discovery script is available now. The worker and outbox migration are planned. See [VERSION](VERSION), [CHANGELOG.md](CHANGELOG.md), and [DEPENDENCIES.md](DEPENDENCIES.md) for integration-specific release and dependency information.

Run the existing EET proxy and a separate Rust worker on the PostgreSQL Debian VM. ORO POS commits payments independently. One task in the worker polls committed payment records. A second task submits queued sales to the local proxy and handles replies and retries. The tasks also run independently of each other, so an EET timeout cannot delay payment capture.

## Discovery and decisions

From this directory, run the catalog discovery script with a read-only role against a representative database.

```sh
psql -X -v ON_ERROR_STOP=1 -d "$OROPOS_DB" -f discover.sql
```

Record the ORO POS and PostgreSQL versions. Compare rows before and after each payment scenario on a staging installation. Check whether a committed transaction row records each eligible payment, and whether `PAID` or `CLOSED` can change for a reason other than receipt of payment. Cover partial payments, mixed tenders, voids, refunds and corrections. Record which rows supply the payment time, register, amount and stable event ID. Confirm what happens on reopen, split, merge and terminal transfer.

Before production, measure the time between payment and submission with the five-second poll and under load, including split tender and worker interruptions. Check the post-commit design against the applicable EET timing rules. Reports can read POK from the custom schema. Finanční správa says that receipts do not need to include POK. [Submission timing](https://eet.gov.cz/cs/zacinam-s-eet/prakticke-informace) · [Readiness at payment](https://eet.gov.cz/cs/zacinam-s-eet/nastaveni-pred-zahajenim-evidence-trzeb) · [Receipt guidance](https://eet.gov.cz/cs/zacinam-s-eet/evidence-trzeb-v-praxi)

## Capture and storage

Create `eet_integration.eet_outbox` with a separate owner. The capture task uses ordinary read-only `SELECT` queries against vendor tables and enqueues rows only in the custom schema. Grant the sender access only to the custom schema. The integration needs no vendor triggers, table changes, foreign keys to vendor tables, or ticket property writes.

Poll every five seconds initially. Fetch a bounded batch of committed, eligible payments in a short read-only transaction. End that transaction before writing the batch to the outbox. Store a stable source event ID and the exact mapped sale data. Use a unique key and `ON CONFLICT DO NOTHING` to make repeated capture safe. Advance any capture checkpoint only after durable enqueue.

Verify that source events are durable and immutable. Rescan eligible retained events if that is cheap enough. Otherwise use overlapping scans and deduplication, with catch-up sized for outages and late commits. A sequence high-water mark by itself can miss late commits. Use short lock and statement timeouts and verify query plans against existing indexes. Pause capture during vendor upgrades because reads can contend with DDL. Test the polling load and limit worker resource use on the shared VM. [PostgreSQL lock modes](https://www.postgresql.org/docs/18/explicit-locking.html)

Store the delivery state, next attempt time, claim token, lease expiry, attempt count, last outcome, and POK in the outbox. Keep credentials outside the repository and restrict access to the database, services and logs.

## Delivery and retries

Run the worker and proxy as separate systemd services. The sender checks the outbox after enqueue, on startup and at the next retry or idle poll. A proxy failure leaves queued sales in PostgreSQL while the capture task continues to poll.

Claim a due outbox row with `FOR UPDATE SKIP LOCKED` in a short transaction. Record the attempt, set the state to `dispatching`, and commit the lease and claim token before the HTTP call. Set the sender's HTTP deadline above the proxy's upstream timeout and the lease above the sender's deadline with time for the result write. Match the claim token and state when saving the result. If the lease expires, recover that row as a potentially sent sale and schedule a repeat.

POST JSON-RPC method `eet.submit` to `http://127.0.0.1:8787/rpc` with `Content-Type: application/json`, a string or integer request ID, and the bearer token if configured. Keep the signing certificate with the proxy. Use `eet.verify` for verification. The proposed `params.data` mapping needs confirmation on the installed ORO POS version.

| Field | Source |
| --- | --- |
| `eic_popl` | Configured taxpayer ID matching the proxy certificate |
| `id_jednotky` | Configured EET unit number |
| `id_pokl` | Configured mapping from the terminal that accepted the payment |
| `porad_cis` | Stable number from the payment event. Use the ticket ID alone only if a ticket represents exactly one EET event and IDs cannot be reused in the relevant scope. |
| `dat_trzby` | Actual payment timestamp, with seconds and explicit offset |
| `celk_trzba` | Eligible CZK amount in a two-decimal string. Validate rounding and refund sign on the source values. |

| Outcome | Outbox action |
| --- | --- |
| `accepted` with a nonempty `pok` | Save POK and available response identifiers in the same update that marks the row complete. |
| Timeout, lost or malformed reply, `unknown`, or expired dispatch lease | Record the outcome and schedule an automatic repeat with `params.first_submission: false`. Send exactly the same `params.data`. The proxy generates a fresh message UUID. |
| Known transient failure before submission, such as proxy busy or `not_sent` | Schedule another attempt. Keep the existing `first_submission` setting because this failure adds no uncertainty about earlier attempts. |
| Permanent request or configuration error, or non-retryable EET rejection | Record the failure and alert the operator. Retry explicitly transient EET errors according to their documented code. |

Use capped backoff and persist the next attempt time. Alert on repeated failures or an aging backlog while continuing transient retries. A timeout can occur after EET accepts a sale. The repeat flag tells EET that the sale may already have been submitted. Store the response message UUID and diagnostic identifiers when available for reconciliation. [Finanční správa retry guidance](https://eet.gov.cz/cs/zacinam-s-eet/prakticke-informace)

## Rollout and rollback

1. Review discovery results and approve the mapping and report integration with the operator. Test on a restored representative database and EET Playground.
2. Install the custom schema and start the worker in capture-only mode. Establish a cutover boundary and compare the queue with the source records. Enable production submission after the timing and reconciliation checks pass.
3. Before a vendor upgrade, pause capture. Run discovery again and repeat the payment fixtures before resuming.
4. For rollback, stop the worker and retain the outbox. Account for payments committed during the interruption before resuming capture and delivery.

## Acceptance checklist

- [ ] Installed-version mapping, payment/refund examples, time and currency rules, and report integration are approved.
- [ ] Committed events appear once. Rolled-back transactions produce none. Capture recovers after restart, late commits and outages.
- [ ] A timeout or crash after dispatch schedules a repeat with identical `data` and `first_submission: false`. An old claim cannot overwrite a newer result.
- [ ] Playground and fault tests cover accepted, rejected, not-sent and ambiguous outcomes. POK is stored only in the custom outbox.
- [ ] Checkout and capture continue while the proxy is slow or offline. Upgrade and rollback have been rehearsed. The operator has reviewed submission timing and reconciliation.
