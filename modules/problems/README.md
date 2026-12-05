# Problems

Owns problem catalog, immutable versions, languages and executable archives. See
`migrations/0002_problems.sql` and the module's `api::ProblemsApi` OpenAPI definition.

- Upload an ICPC ZIP to `POST /api/problems/{id}/versions` as a raw body. The
  module stores member bytes and a canonical manifest at `blobs/sha256/<sha256>`
  in the configured private S3-compatible bucket before inserting the version.
  The same manifest in the same problem resolves to the same version. A
  testcase-only ZIP extends the currently active version when available.
- Activate a version with `PUT /api/problems/{id}/active-version`. Submissions
  retain their chosen version ID. Public material reads are scoped to statement,
  attachment and sample hashes in the active version; private test data and
  validator files are not available through those routes.
- Set `DOJ_S3_BUCKET`, optional `DOJ_S3_ENDPOINT` and `DOJ_S3_REGION`, and the
  standard AWS credentials used by the S3-compatible client. Leave the runner
  prefix at its default `blobs/sha256`.
- Server composition uses `router_with_verification` to hand parsed jury
  submissions to the judging module. The upload response includes the
  number discovered and newly scheduled, or the scheduling error. Scheduling
  is keyed by immutable version and reference path in the judging module.

The package parser works independently of a database or S3. Its tests cover
canonicalization, duplicated testcase content, legacy metadata, grouped
testcases and multi-pass imports. To run the real PostgreSQL HTTP lifecycle
test against an isolated schema, provide a development `DJ_PG_URL` and run:

```sh
cargo test -p domjudge-problems
cargo test -p domjudge-problems --test http -- --ignored
```

### Legacy named comparators and interactive validators

`domjudge-problem.ini` can name an uploaded `output_validator` via `special_compare`. A bundled output validator takes precedence. Otherwise the exact name must identify one registry archive. Import pins its SHA-256 and member blobs to the problem version; exporting the problem ZIP preserves its original files and INI name. To move a ZIP using a named comparator to a new installation, transfer the corresponding executable archive in the registry too.

Registered comparators use an executable archive with `build` or `run` and the DOMjudge compare ABI (input, answer, feedback directory, configured flags; contestant output on stdin; exit 42 or 43). Like DOMjudge 9.0.2, import uses basenames and marks `build` and `run` executable. The registry requires a root `build` or `run`; source-only legacy archives must include an explicit build script.

Explicitly interactive packages (`validation: custom interactive` or an interactive `type`) can migrate a named `special_run` executable of registry type `run`. Its archive is pinned as the interactive jury program. Bundled interactive validators take precedence. The runner uses its two-isolate pipe and preserves the interactive ABI and any configured validator flags. This registry-only import extends DOMjudge 9.0.2 ZIP import, which requires bundled files for `custom interactive`; the registered executable follows its existing judgehost runjury contract.

In batch mode, an archive with the exact pinned 9.0.2 stock `run` member and, optionally, its exact no-op `build` member maps to ordinary native stdin/stdout redirection without executing the legacy wrapper. Arbitrary batch wrappers are not supported. Set `DJ_STOCK_RUN_ZIP` to a pinned DOMjudge 9.0.2 `sql/files/defaultdata/run.zip` when running the PostgreSQL fixture to verify this path with the original release bytes.

### Package-supplied files

[Problem Package Format 2025-09](https://icpc.io/problem-package-format/spec/2025-09.html#included-files) files under `include/default/` and `include/<language>/` are staged in the submission working directory. The selected language overlays the default, and both override a submitted file at the same relative path. A language-specific `main.*` source acts as the driver. The judging snapshot uses the package asset digests, while submission quota and source downloads use the original submitted files. The language is selected from the catalog's known language name or unambiguous configured source endings.

### Compile and validator resource policies

Explicit [2025-09 resource settings](https://icpc.io/problem-package-format/spec/2025-09.html#resource-guarantees) set the task's CPU (`compilation_time` and `validation_time`, in seconds), memory (`compilation_memory` and `validation_memory`, in MiB), and validator output budget (`validation_output`, in MiB). The control plane converts to milliseconds and KiB. Explicit CPU values also scale the wall limit using the existing compile 2× and validator 3× ratios. An omitted setting keeps the existing task defaults. Contestant time, memory, and output use the separate submission limits.

For [ICPC 2025-09 reference submissions](https://icpc.io/problem-package-format/spec/2025-09.html#example-submissions),
top-level `score` entries in `submissions/submissions.yaml` accept a single
number or a two-number inclusive interval. Matching directory rules are
inherited and constraints are intersected. Selectors support component-local
wildcards and brace alternatives; unsupported patterns on score rules fail
explicitly. Compare against the completed effective judging score. Per-test
and per-group score assertions are separate. Legacy `@EXPECTED_SCORE@`
keeps the original DOMjudge verdict-marker meaning.

Reference programs can set the 2025-09 language code and a program-relative
`main_file` in `submissions.yaml`. The scheduler retains nested source paths.
An included driver determines the entry when present; otherwise the scheduler
uses the explicit main file, a matching `main.*`, or the first path in
lexicographic order. An explicit main file conflicts with an included driver.

The six [2025-09 predefined reference directories](https://icpc.io/problem-package-format/spec/2025-09.html#predefined-directories)
apply verdict rules over all sample and secret testcases. Their rules combine
with each matching `submissions.yaml` constraint. Legacy archives still use
their aggregate verdict categories.

Explicit `permitted` and `required` verdict lists in the same format can apply
to all testcases or to a data-relative scope. Scoped testcase IDs are resolved
against the version's testcase manifest, including after a testcase-only
update. Reference verification uses executed cases from the effective judging.
It does not treat absent runs as passing a requirement they could still violate.
Scoped `score` constraints match declared secret groups (including the overall
`secret` group) and compare inclusive bounds against the effective judging's
group aggregation. Unmatched groups and absent aggregate scores are shown as
unavailable. Matching `judge_message` rules search the final retained checker
`judgemessage.txt` in any testcase in scope, using exact, case-sensitive byte
matching. Only match flags reach the control plane. Legacy manifests that
recorded the rule without its string remain unverified.
