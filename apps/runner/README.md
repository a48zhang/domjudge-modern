# Judge runner

Build: `cargo build --release -p domjudge-runner-app`.

Run on a Linux worker with provisioned ioi/isolate, cgroups v2, and the
configured compiler/interpreter toolchains. The runner requires no database
credentials. Its command receives the API base and pre-registered judgehost
identity through `DOJ_SERVER_URL`, `DOJ_WORKER_ID` and `DOJ_WORKER_TOKEN`.

The bucket is configured with `DOJ_S3_BUCKET`, optional `DOJ_S3_REGION`,
`DOJ_S3_ENDPOINT`, `DOJ_S3_PREFIX` (default `blobs/sha256`) and standard
AWS credentials. Compiled artifacts and bounded evaluation diagnostics are
written under their SHA-256; source, test data, and validators are downloaded
by content hash. Disk caching uses `DOJ_RUNNER_CACHE` and `DOJ_CACHE_BYTES`.

Use `DOJ_RUNNER_SLOTS` (default 1) and `DOJ_BOX_ID_BASE` (default 0).
Each slot reserves two non-overlapping consecutive isolate box IDs. For a
CPU affinity mask set `DOJ_CPUSET`; this invokes the Linux `taskset` utility.
The CLI path is controlled by `DOJ_ISOLATE`. Current upstream isolate uses
cgroup accounting with `--cg`; `DOJ_ISOLATE_CG_TIMING=1` adds `--cg-timing`
only for an installed variant that supports that option.

Worker integration exercises the actual isolate host:
```
DOJ_BOX_ID_BASE=20 cargo test -p domjudge-runner --test isolate_smoke -- --ignored
```

Java/Kotlin use a configured language toolchain archive. A testcase for a
catalog language with a `java`, `kt`, or `kts` extension runs the compiled
contestant launcher with `JAVA_TOOL_OPTIONS=-XX:+UseSerialGC` and inherits a
single CPU via `taskset`. `DOJ_JVM_CPU` optionally sets the CPU ID explicitly.
When unset, the runner uses the first CPU of `DOJ_CPUSET` if configured, or
the first CPU allowed to the runner process. Compile steps, validators and
non-JVM languages keep their existing CPU affinity and environment. The
toolchain supplies a launcher that starts the JDK and preserves the JVM
environment. The judgehost must provide the JDK and `taskset`.
