# Dependencies

| Dependency | Use |
| --- | --- |
| PostgreSQL with an ORO POS database and a read-only login | Schema discovery now and payment capture once the worker is implemented |
| `psql` | Runs the discovery script |
| EET proxy in this repository (`../..`) | Planned local runtime dependency over JSON-RPC on loopback. The worker requires `eet.submit` with `first_submission` support and a POK in successful replies. The minimum compatible proxy version is pending end-to-end testing. |

The discovery script has no package dependencies. The worker will declare its own build dependencies in this directory when implemented. The integration uses an independently deployed proxy process.
