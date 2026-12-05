# DOMjudge web

`npm ci` installs the pinned dependencies. `npm run dev` starts the SPA and forwards
`/api` to the local control plane on port 9000. Set `VITE_DEV_API` to point at
a different local service. `npm run build` type-checks and creates the static
bundle in `dist/`; production hosting must rewrite application routes to
`index.html`. Serve the API under `/api` on the same origin or set the
explicit `VITE_API_BASE` with browser-origin access configured on the API.

## API generation

After building the Rust workspace, run `npm run api:from-server`. The
generator reads the composed OpenAPI 3.1 document from the local
`domjudge-server openapi` command and regenerates `src/api/schema.ts`.
Specify an alternate executable as the first argument on a release build.
Use `DJ_CHECK_OPENAPI=1 npm run api:from-server` in CI to detect drift.
The backend also exposes `GET /api/openapi.json`.

## Browser tests

`npm run dev:mock` enables the MSW browser fixtures; they are excluded from
the production build. Use login `team` / `demo` for the mock contestant.
`npx playwright install chromium` and `npm run test:e2e` run the mock
browser tests. Set `CHROMIUM_PATH` to use an installed Chromium binary.

For the real-backend browser smoke, run the server against a disposable
migrated database and bootstrap an administrator. Then set
`DJ_WEB_REAL_API`, `DJ_WEB_REAL_USER` and `DJ_WEB_REAL_PASSWORD` and run
`npm run test:e2e`. The smoke creates fixture records only in that server.

Set `DJ_WEB_REAL_STORAGE=1` only on a server with disposable S3-compatible
storage to exercise the full submit route from the browser. That coverage
creates a fixture contest and team, uploads an ICPC ZIP and compiler ZIP,
registers the language, and logs in as the contestant to upload and submit a
source file and read the stored source. It confirms submission acceptance by
the control plane; execution and verdict parity are covered separately by the
runner and conformance suites.

Verified locally:
- `npm run build` succeeds from the actual generated core OpenAPI contract.
- `CHROMIUM_PATH=/tmp/chromium npm run test:e2e` passed two Browser + MSW cases:
  public scoring and team access; contestant login, upload, acceptance, source.
- `CHROMIUM_PATH=/tmp/chromium DJ_WEB_REAL_API=http://127.0.0.1:9018 DJ_WEB_REAL_USER=web-admin DJ_WEB_REAL_PASSWORD=<disposable-password> DJ_WEB_REAL_STORAGE=1 npm run test:e2e`
  passed two browser cases against a real backend: public scoreboard filters,
  team updates over SSE without a reload, administrator problem creation and
  configuration readiness; contestant login, source upload, accepted submission
  and source viewing. PostgreSQL and the S3-compatible store were disposable.

When CDS is active, the web app accesses its separate service on `/cds-api`
by default. For Vite development set `VITE_DEV_CDS` to the CDS service
origin; in production map the prefix to the CDS API, or build with
`VITE_CDS_API_BASE` for an alternative configured origin. CDS administration
requires a separate CDS credential.

The compact UI uses Tailwind 4, shadcn New York v4
[Button](https://ui.shadcn.com/r/styles/new-york-v4/button.json) and
[Input](https://ui.shadcn.com/r/styles/new-york-v4/input.json), with local
compact sizing. CodeMirror is loaded when source is opened, and the optional
CDS pages load at navigation.

Jury submissions continuously append 50-row batches using the server's opaque
cursor and virtualize the visible rows in one scroll surface. Filters are
applied on the server; changing a filter or contest starts a new list. SSE
refreshes the latest batch; loaded older batches remain snapshots until
refreshing the list and scrolling back.

For the persisted browser check, set `DJ_WEB_PAGINATION_DB` to the same
**disposable loopback PostgreSQL** URL as the live backend, enable
`DJ_WEB_REAL_STORAGE=1`, and run
`npx playwright test tests/live.spec.ts -g 'contestant uploads a source' --workers=1`.
The fixture adds 257 older submissions, scrolls through all 258 persisted rows
via six cursor fetches, and verifies that changing the validity filter starts
a fresh list. It also exercises the participant's own mini-scoreboard row and
the singular `/team/submission/:id` link emitted by the native submit CLI.
This case passed against disposable PostgreSQL 17.12 and RustFS 1.0.7.

Submission run diagnostics use typed staff endpoints. The jury view retrieves
compare output, validator logs and interactive transcripts on demand, as plain
text. The team view expands only server-authorized sample verdict and timing
rows. Jury settings expose the per-contest team sample visibility switch.
Candidate results can be opened from the rejudging detail without editing the
active result.

Set `DJ_WEB_DIAGNOSTICS_DB` to the same disposable loopback database as the
live server and configure its disposable loopback S3 credentials to add the
diagnostics fixture. This verifies actual object-backed staff log retrieval
and the team projection before and after enabling sample detail. The fixture
inserts completed run metadata and test diagnostic objects; it does not run
contestant code.
