# Judging
Owns submission admission, source references, per-task leases, verdict aggregation, staged rejudging and judgehost state. The identity layer injects AuthContext; Worker actions use the identity and registered judgehost ownership. Runner authenticates over HTTP and does not query PostgreSQL.

- Web clients upload each source via `POST /api/judging/source`, then submit the ordered names and hashes to `POST /api/judging/submissions`. The DOMjudge 9.0.2 command-line submission adapter accepts its multipart fields at `POST /api/contests/{id}/submissions`.
- Claim / renew / result operate on task IDs. Expiry requeues only that task; each claim increments its lease epoch. Results from stale epochs are rejected and identical retries are idempotent. The active verdict is independent of staged rejudge candidates.
- Compiler archives use the DOMjudge build/run contract; program and runtime sidecars are transferred through immutable artifact objects. Custom verifiers can run an existing program, build a grouped executable, or compile C/C++ sources in the judge sandbox.
- IOI score configuration follows test group pass/fail, sum, min and dependency metadata; accepted checker feedback may supply absolute or relative scores. Compilation logs, result timestamps, and usage are recorded.
- Explicit runner internal errors disable a host or pause a problem only when their diagnostic scope identifies that boundary. Resolved problem errors allow scheduling again.

## Verify
Apply migrations 0000 through 0007 to an empty disposable PostgreSQL 17 database. Run:
```sh
psql "$DJ_JUDGING_TEST_URL" -v ON_ERROR_STOP=1 -f modules/judging/tests/leases.sql
psql "$DJ_JUDGING_TEST_URL" -v ON_ERROR_STOP=1 -f modules/judging/tests/ccs_runs.sql
cargo test -p domjudge-judging
cargo test -p domjudge-judging --test api -- --ignored
cargo test -p domjudge-runner
```
The PostgreSQL fixture covers real claims, stale/duplicate results, staged cancellation and atomic apply, and weighted scoring with a failed dependency. The HTTP test uses an isolated database and in-memory object storage. The runner's default smoke test uses known trusted fixtures and tests its process/artifact contracts only. To exercise kernel isolation on a prepared judgehost, run the separately ignored runner smoke test with `DOJ_ISOLATE`.

Static validators and legacy custom grader scripts have no verified execution parity. The checked compiler archive, custom checker and multi-pass fixtures provide protocol-level evidence only; they do not establish all published language/validator archives work unchanged against a real isolate deployment.
