# BAPCtools compatibility

## Pinned client and fixture

The unmodified [BAPCtools 2026.10.0 release](https://pypi.org/project/bapctools/2026.10.0/) runs on CPython 3.12.16. The wheel was checked against the published SHA-256 `46b49c8546d658832b48a7412fd0e5ae42972983e31e85d96104b361bf19fc72`. Only the release's normal language configuration was overridden locally to use CPython instead of unavailable PyPy. No BAPCtools source was modified.

The synthetic Sum package uses the same inputs and answers as `conformance/control_plane.py`. The validator source uses the pinned release's normal C++ validation header; the small contest PDF used for online export is a synthetic fixture, not a compiled problem statement.

## Verified authoring and package transport

- `bt validate --input --answer`, `bt run`, `bt test submissions/accepted/sum.py data/sample/01.in`, and `bt zip --kattis --no-generate` ran successfully. The accepted program returned 3 on the sample. ZIP mode intentionally disables LaTeX PDF generation; the tool emitted the native 2025-09 ZIP with nested `sum/statement/problem.en.tex`.
- The real ZIP passed upload/activation against a disposable PostgreSQL and RustFS-backed core. Public sample download matched the input/answer, and jury export preserved the statement source, private input, validators and reference program bytes. The modern package recognizer lists the primary `statement/problem.en.tex` as downloadable source without rendering or converting it to PDF; helper macros or nested assets remain archive members.
- The initial direct `bt solve_stats` failed with HTTP 404 at `/api/v4/contests`. A diagnostic path-only loopback relay translated the base to `/api/ccs`, stripped the trailing slash and preserved queries and response bodies. All eight GETs returned 200 before the unmodified CLI failed on missing DOMjudge extension `judgements[].valid`. A generic standard endpoint or path alias alone therefore did not prove BAPCtools compatibility. The scoped DOMjudge v4 alias was subsequently verified with an unmodified direct run: the output macro reports A with one submission, one solved team and zero pending, and all three activity/language/team charts are real PDFs.

- Unmodified `bt export --legacy` exited 0 against the same disposable core. It created a new contest, uploaded and read back the identical contest PDF, attached the sole problem as A, activated the package and preserved the catalog time limit of 2.75 seconds.

## Native DOMjudge API contract for the tested commands

The pinned package derives its endpoint by appending `/api/v4` to the supplied server URL unless already present, using HTTP Basic credentials. `solve_stats` discovers the contest, gets the trailing-slash contest document with duration and freeze duration, then reads problems, submissions, `teams?public=1`, languages, judgement types, and judgements. Judgements are linked to their submission ID and must carry `valid`. The compatibility projection should present the effective judgement with `valid:true`, exclude staged/superseded outcomes, and use public-team filtering for the explicit query.

For native `bt export`, the pinned Python release first discovers the contest via `GET /contests`. If absent, it submits multipart `POST /contests`, file part `yaml`, and expects the created contest ID as a JSON string. The fixture already has matching `name`, `rgb` and `time_limit` in `problems.yaml`, so no interactive rewrite prompt is needed. The client always opens a local `contest.<language>.pdf` and POSTs it as multipart `problemset` to `/contests/{id}/problemset`; The pinned release prints a skip message on HTTP 404 but also increments its error count and exits nonzero. The tested adapter stores the document in CAS and serves the same bytes as `application/pdf`. The remainder of the exchange uses:

| Endpoint under `/api/v4` | Request and result |
| --- | --- |
| `GET /contests/{id}/problems` | List current problems; aliases `short_name`, `id`, or `externalid` let it match the local slug. |
| `POST /contests/{id}/problems/add-data` | Multipart `data` is `problems.yaml`; only called when the remote problem list is empty. DOMjudge returns an array of external API IDs, and the client lists problems again. |
| `GET /users` | Access-controlled user collection; the caller needs an entry with its `username` and a truthy linked `team` for unattended use and reference runs. Do not expose passwords or source data here. |
| `POST /contests/{id}/problems` | Multipart `zip` and optional form `problem` for the matched API ID. DOMjudge returns `problem_id` and `messages`. The backend can use the existing catalog, immutable import and attachment services under the same administrative permission. |

The `--kattis` ZIP omits the explicit time limit, so the adapter carries over `problems.yaml time_limit` when it is absent in the package. The package's explicit limit has priority (modern YAML, legacy INI, then legacy ZIP-root `.timelimit`). The actual pinned `bt zip --legacy --no-solutions --no-generate` wrote a root `.timelimit` of `2.75` in this environment but returned nonzero because TeX Live lacked `pdflatex.fmt`; only the emitted metadata artifact is used as a supplemental probe, not evidence of legacy PDF generation.

The legacy write authorizations and response shapes are in the [DOMjudge 9.0.2 ContestController](https://github.com/DOMjudge/domjudge/blob/9.0.2/webapp/src/Controller/API/ContestController.php#L75-L123) and [ProblemController](https://github.com/DOMjudge/domjudge/blob/9.0.2/webapp/src/Controller/API/ProblemController.php#L59-L115), and the problem ZIP attachment path in [the same controller](https://github.com/DOMjudge/domjudge/blob/9.0.2/webapp/src/Controller/API/ProblemController.php#L177-L237). The [BAPCtools command documentation](https://github.com/RagnarGrootKoerkamp/BAPCtools/blob/main/doc/commands.md) distinguishes authoring, export and solve statistics.

## Running the acceptance

Set PostgreSQL installation tools on PATH (including `initdb` and `postgres`), install pinned `bapctools==2026.10.0` in a disposable venv with `boto3` available to its Python, and set absolute executable paths:

```sh
DJ_BAPC_BT=/path/to/venv/bin/bt \
DJ_BAPC_RUSTFS=/path/to/rustfs \
DJ_BAPC_CORE_BIN=/path/to/domjudge-server \
DJ_BAPC_ARTIFACTS=/path/to/synthetic-evidence \
  conformance/clients/bapctools.sh
```

The script creates random local credentials and fresh storage, starts only loopback listeners, builds the package, checks solution stats (A: one submission, one solved team, zero pending) and verifies an actual native export into a newly created contest. `DJ_BAPC_REQUIRE_EXPORT=0` omits the latter explicitly. Optionally pass `DJ_BAPC_LEGACY_ZIP` to check an independently produced fixture containing root `.timelimit` of `2.75`. Logs (including `export.log`), fixture ZIP and solve-stats artifacts are written to the designated directory. It does not run online judging, source-code download, optional conflict prompts, or submission to an external contest.
