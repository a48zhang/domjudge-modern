# Contest module

Mount `contest::router(pool)` with the application identity middleware and the identity service extension. The module owns contests, problem assignments, teams, categories, affiliations, clarifications, balloon issuance and printing. It reads effective judging state; it never writes submissions or judgings. It publishes existing event-table entries from the associated write statement.

- `setup`: contest configuration and lifecycle, roster and problem assignment, teams/groups TSV, admin accounts TSV, and scheduled contest YAML. Group and organization ownership is contest-scoped.
- `scoreboard`: statement-based read model with a pure calculator, weighted ICPC pass/fail, freeze and team visibility, excluded clock intervals, and IOI aggregation of scores supplied by judging.
- `ops`: clarification tickets and reads; idempotent balloon projection from effective AC events; a text-printing queue with page/frequency limits and printer acknowledgement.
- `ccs`: CCS 2022-07-shaped reads under `/api/ccs`. The authenticated standard event feed bootstraps read objects and streams changes with UUIDv7 continuation. The previous internal stream remains at `/api/contests/{external}/event-feed`.
- `ccs::shadow`: reconciles an external NDJSON payload plus explicit remote-local ID mappings. It can diff effective verdicts and mapped ICPC ranks, solve counts and penalties. An operator-configured CCS feed can be followed live by POSTing the mapping to `/api/contests/{id}/shadow-live` and reading the SSE diff stream; it runs only while requested and reports upstream interruptions.

Before asserting compatibility: validate Resolver and presentation-tool behavior against both source systems, including detailed runs, dynamic language state on the CCS feed, long-lived transport, staged rejudge semantics and real contest snapshots; validate the standard submit CLI write adapter, configured Shadow access to the venue CCS and printer delivery process. Accounts are stored as password hashes and are not exported as reusable plaintext TSV. IOI subtask adjudication is a judging contract and is not implemented by this module. Lifecycle emulation includes manual transitions and schedule-based public visibility; the full automatic/jury scheduling and final data lifecycle still need parity acceptance.

## Targeted tests

`cargo test -p contest` exercises clock, freeze, penalty, lifecycle and external judgement reconciliation. `DJ_CONTEST_TEST_DATABASE_URL=... cargo test -p contest --test pg_http -- --ignored` exercises the real PostgreSQL/Axum path on a disposable database with workspace migrations pre-applied.

For live Shadow, configure the application’s `DOMJUDGE_SHADOW_CCS_BASE` with the trusted CCS API base and, where required, set both `DOMJUDGE_SHADOW_CCS_USERNAME` and `DOMJUDGE_SHADOW_CCS_PASSWORD`. Request payloads select only a contest within the configured endpoint. A localhost mock exercises an NDJSON source, the source scoreboard and the diff and completion frames; an actual venue feed remains a separate operational acceptance.
