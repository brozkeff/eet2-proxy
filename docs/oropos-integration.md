# ORO POS integration plan

This plan targets PostgreSQL and the existing EET proxy on the same Debian VM. The Rust watcher connects to PostgreSQL and to the proxy over loopback. Implementation and production deployment require validation against the installed ORO POS version.

## Discovery and decisions

From the repository root, run the catalog discovery script with a read-only role against a representative database.

```sh
psql -X -v ON_ERROR_STOP=1 -d "$OROPOS_DB" -f integrations/oropos/discover.sql
```

Record the ORO POS and PostgreSQL versions. Compare rows before and after each payment scenario on a staging installation. Check whether a committed transaction row records each eligible payment, and whether `PAID` or `CLOSED` can change for a reason other than receipt of payment. Cover partial payments, mixed tenders, voids, refunds and corrections. Record which rows supply the payment time, register, amount and stable event ID. Confirm what happens on reopen, split, merge and terminal transfer.

Before production, measure the time between payment and submission on the installed version and review the design against the applicable EET timing rules. Include split tender, worker interruption and the five-second polling fallback. Finanční správa also says that receipts do not need to include POK. Reports can read it from the custom schema; verify how the installed ORO POS version can display external data if an in-POS report is required. [Submission timing](https://eet.gov.cz/cs/zacinam-s-eet/prakticke-informace) · [Readiness at payment](https://eet.gov.cz/cs/zacinam-s-eet/nastaveni-pred-zahajenim-evidence-trzeb) · [Receipt guidance](https://eet.gov.cz/cs/zacinam-s-eet/evidence-trzeb-v-praxi)

## Capture and storage

Create `eet_integration.eet_outbox` in the same database. Store the source identity and a minimal payment snapshot, with a unique key per verified business event. Use a separate owner for deployment and grant the watcher only the source reads and custom-schema writes it needs. Keep vendor table definitions and ticket properties free of integration columns, foreign keys and POK writes.

Once the source transition is verified, a lightweight `AFTER` trigger can insert the snapshot with `ON CONFLICT DO NOTHING`. Use only the captured row values, perform no network calls, and let the insert roll back with the POS transaction. If a separate lookup is necessary to reconstruct the payment, verify that it cannot change the event before submitting. `NOTIFY eet_queue` with an empty payload can reduce dispatch latency, but a full notification queue can fail the issuing transaction at commit. Enable trigger notifications only if testing and the operator accept that behavior. If capture is performed by a separate integration transaction, issue the notification there when a separate sender is listening. [PostgreSQL NOTIFY](https://www.postgresql.org/docs/18/sql-notify.html)

The trigger adds synchronous I/O and a dependency on the custom schema. Creating it acquires a lock that conflicts with POS writes. Use a maintenance window and a short `lock_timeout` for installation and removal. If POS commits must succeed independently of the integration, poll the source instead. Verify that source events are durable and immutable. Use an overlapping scan with deduplication and a catch-up window sized for outages and late commits, or rescan all eligible retained events if that is cheap enough. A sequence high-water mark by itself can miss late commits. Pause capture during vendor upgrades because even read-only queries can contend with DDL. [PostgreSQL lock modes](https://www.postgresql.org/docs/18/explicit-locking.html) · [OROCUBE database guidance](https://pos.orocube.com/helpdesk/floreant-pos-database/)

Store the immutable mapped request data, state, claim token and lease expiry, attempt and response metadata, and POK in the same outbox. Keep credentials outside the repository and restrict access to the database, services and logs.

## Watcher and delivery

Run the watcher and proxy as separate systemd services on the PostgreSQL VM. Start with one Rust watcher. If capture emits notifications, commit `LISTEN eet_queue` on a dedicated connection before scanning pending work. Rescan on notifications, every five seconds and after reconnect. Without a notification producer, use the same five-second poll. [PostgreSQL LISTEN](https://www.postgresql.org/docs/16/sql-listen.html)

Claim a due outbox row with `FOR UPDATE SKIP LOCKED` in a short transaction. Persist the exact request data, a dispatching state, a lease and a unique claim token before committing. Release database locks before the HTTP call. Bound the HTTP deadline and give the lease enough time for the request and result write. Every result update must match the claim token and state. When a dispatch lease expires, move the row to reconciliation because the previous worker may have submitted it. A claim token cannot cancel an HTTP request that has already started.

POST JSON-RPC method `eet.submit` to `http://127.0.0.1:8787/rpc` with `Content-Type: application/json`, a string or integer request ID, and the bearer token if configured. Keep the signing certificate with the proxy. Use `eet.verify` for verification. The proposed `params.data` mapping needs confirmation on the installed ORO POS version.

| Field | Source |
| --- | --- |
| `eic_popl` | Configured taxpayer ID matching the proxy certificate |
| `id_jednotky` | Configured EET unit number |
| `id_pokl` | Configured mapping from the terminal that accepted the payment |
| `porad_cis` | Stable number from the payment event. Use the ticket ID alone only if a ticket represents exactly one EET event and IDs cannot be reused in the relevant scope. |
| `dat_trzby` | Actual payment timestamp, with seconds and explicit offset |
| `celk_trzba` | Eligible CZK amount in a two-decimal string. Validate rounding and refund sign on the source values. |

- Complete an `accepted` sale with a nonempty `pok` in the same update that stores the response metadata. Store `message_uuid`, EET code and diagnostic identifiers when available.
- Surface `rejected` and permanent request errors to the operator. Reserve `verified` for `eet.verify`.
- Retry known transient pre-dispatch failures with backoff, such as proxy busy or `not_sent`. Treat a lost or malformed result, `unknown`, or an interrupted dispatch as ambiguous. Alert the operator promptly and follow an approved reconciliation and resubmission procedure. For an approved repeat, preserve `data` and set `first_submission` to `false`. The proxy generates a new message UUID. Record each attempt and resolution.

## Rollout and rollback

1. Review discovery results and approve the mapping and report integration with the operator. Test on a restored representative database and EET Playground.
2. Install the custom schema and watcher disabled. Backfill or establish a cutover boundary using the verified source semantics; reconcile the boundary to prevent missed or duplicated events.
3. If using a trigger, install it during a maintenance window. Start the watcher in capture-only mode and compare captured events with source records. Enable production submission after the timing and reconciliation checks pass.
4. Monitor backlog, failed claims, ambiguous outcomes and service health. Keep a documented operator reconciliation procedure.
5. Before a vendor upgrade, stop capture and remove the trigger if installed. Run discovery again against the upgraded schema and repeat the payment fixtures before re-enabling capture.
6. For rollback, stop new dispatches, stop the watcher and remove or disable any trigger with bounded lock acquisition. Retain the custom records. Verify POS operation and account for events committed during the interruption before resuming.

## Acceptance checklist

- [ ] Installed-version mapping, payment/refund examples, time and currency rules, and report integration are approved.
- [ ] Committed events appear once; rolled-back transactions produce none; notification loss and restart recover through polling.
- [ ] Concurrent claims and expired leases cannot overwrite newer claims; a crash after dispatch requires reconciliation.
- [ ] Playground tests cover accepted, rejected, not-sent and ambiguous outcomes, with POK stored only in the custom table.
- [ ] Upgrade and rollback have been rehearsed. If enabled, the trigger has been installed and removed in staging with a bounded lock wait.
- [ ] Checkout load tests cover capture latency and failure behavior. The operator has approved submission timing and reconciliation.
