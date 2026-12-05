#!/usr/bin/env bash
# Unmodified BAPCtools on a local-only contest and object store.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
root=$PWD
: "${DJ_BAPC_BT:?absolute path to BAPCtools 2026.10.0 bt}"
: "${DJ_BAPC_RUSTFS:?absolute path to the local RustFS binary}"
: "${DJ_BAPC_CORE_BIN:?absolute path to the core binary}"
: "${DJ_BAPC_ARTIFACTS:?path for synthetic evidence}"
artifacts=$(mkdir -p -- "$DJ_BAPC_ARTIFACTS"; realpath -- "$DJ_BAPC_ARTIFACTS")
for path in "$DJ_BAPC_BT" "$DJ_BAPC_RUSTFS" "$DJ_BAPC_CORE_BIN"; do
  [[ "$path" = /* && -x "$path" ]] || { echo "Expected absolute executable: $path" >&2; exit 2; }
done
bt_python="$(dirname -- "$DJ_BAPC_BT")/python"
skel=$("$bt_python" -c 'import bapctools,pathlib; print(pathlib.Path(bapctools.__file__).parent / "resources/skel/problem")')
tmp=$(mktemp -d)
cleanup() {
  for p in "${core_pid:-}" "${s3_pid:-}" "${pg_pid:-}"; do
    [[ -z "$p" ]] || { kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; }
  done
  rm -rf -- "$tmp"
}
trap cleanup EXIT
export HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/home/.config" MPLCONFIGDIR="$tmp/home/.matplotlib"
export PATH="$(dirname -- "$DJ_BAPC_BT"):$PATH"
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
export DJ_BAPC_FIXTURE="$tmp/fixture"
mkdir -p "$XDG_CONFIG_HOME/bapctools" "$tmp/rustfs"
cat >"$XDG_CONFIG_HOME/bapctools/languages.yaml" <<'YAML'
python3:
    name: 'Python 3 (CPython fixture)'
    compile: 'python3 -m py_compile {files}'
    run: 'python3 "{mainfile}"'
YAML
"$DJ_BAPC_BT" --version | tee "$artifacts/version.log"
grep -q 'BAPCtools version 2026.10.0' "$artifacts/version.log"

(
  mkdir -p "$DJ_BAPC_FIXTURE/sum/"{data/sample,data/secret,input_validators/sum,answer_validators/sum,submissions/accepted,statement}
  cd "$DJ_BAPC_FIXTURE"
  cat >contest.yaml <<'YAML'
name: BAPCtools fixture
contest_id: icpc-fixture
start_time: 2026-01-01T12:00:00+00:00
duration: '4:00:00'
scoreboard_freeze_duration: '1:00:00'
YAML
  cat >problems.yaml <<'YAML'
- id: sum
  label: A
  name: Sum
  rgb: '#000000'
  time_limit: 2.75
YAML
  cd sum
  cat >problem.yaml <<'YAML'
problem_format_version: '2025-09'
type: pass-fail
name:
  en: Sum
uuid: 5f0ed012-6a12-487c-81db-192f270d61cb
credits: Fixture
license: cc0
limits:
  time_resolution: 0.25
  time_limit: 2.75
YAML
  printf '%s\n' '\problemname{Sum}' 'Add two integers.' >statement/problem.en.tex
  printf '1 2\n' >data/sample/01.in; printf '3\n' >data/sample/01.ans
  printf '2 5\n' >data/secret/01.in; printf '7\n' >data/secret/01.ans
  cp "$skel/input_validators/input_validator/validation.h" input_validators/sum/validation.h
  cp "$skel/answer_validators/answer_validator/validation.h" answer_validators/sum/validation.h
  cat >input_validators/sum/validate.cpp <<'CPP'
#include "validation.h"
int main(int argc, char** argv) {
  InputValidator v(argc, argv);
  v.read_integer("a", 1, 2);
  v.space();
  v.read_integer("b", 2, 5);
  v.newline();
}
CPP
  cat >answer_validators/sum/validate.cpp <<'CPP'
#include "validation.h"
int main(int argc, char** argv) {
  std::ifstream in(argv[1]);
  long long a, b;
  in >> a >> b;
  AnswerValidator v(argc, argv);
  auto x = v.read_integer("answer", 3, 7);
  v.newline();
  v.check(x == a+b, "incorrect answer data");
}
CPP
  printf '%s\n' 'print(sum(map(int, input().split())))' >submissions/accepted/sum.py
  "$DJ_BAPC_BT" validate --input --answer -B -j 1 2>&1 | tee "$artifacts/validate.log"
  "$DJ_BAPC_BT" run -B -j 1 2>&1 | tee "$artifacts/run.log"
  "$DJ_BAPC_BT" test submissions/accepted/sum.py data/sample/01.in -B -j 1 2>&1 | tee "$artifacts/test.log"
  "$DJ_BAPC_BT" zip --kattis --no-generate -B -j 1 2>&1 | tee "$artifacts/zip.log"
  cp sum.zip "$artifacts/sum.zip"
)
pg_port=${DJ_BAPC_PG_PORT:-38641}
core_port=${DJ_BAPC_CORE_PORT:-43067}
s3_port=${DJ_BAPC_S3_PORT:-39081}
pg_user=${DJ_BAPC_PG_USER:-$(id -un)}
export DATABASE_URL="postgresql://$pg_user@127.0.0.1:$pg_port/postgres"
export DOMJUDGE_BIND="127.0.0.1:$core_port" DJ_BAPC_CORE="http://127.0.0.1:$core_port"
export DOMJUDGE_JWT_SECRET="$(python -c 'import secrets; print(secrets.token_hex(32))')"
export DJ_BAPC_ADMIN_PASSWORD="$(python -c 'import secrets; print(secrets.token_urlsafe(24))')"
export DOJ_S3_ENDPOINT="http://127.0.0.1:$s3_port" DOJ_S3_REGION=us-east-1 DOJ_S3_BUCKET=bapc-fixture
export AWS_ACCESS_KEY_ID=bapc-fixture-key AWS_SECRET_ACCESS_KEY="$(python -c 'import secrets; print(secrets.token_hex(24))')"
initdb -D "$tmp/pg" -U "$pg_user" --no-locale -E UTF8 --auth=trust >/dev/null
postgres -D "$tmp/pg" -h 127.0.0.1 -p "$pg_port" -k '' >"$artifacts/postgres.log" 2>&1 & pg_pid=$!
for _ in {1..40}; do pg_isready -q -h 127.0.0.1 -p "$pg_port" && break; sleep .1; done
(
  cd "$tmp"
  export RUSTFS_ACCESS_KEY="$AWS_ACCESS_KEY_ID" RUSTFS_SECRET_KEY="$AWS_SECRET_ACCESS_KEY"
  exec "$DJ_BAPC_RUSTFS" server --address "127.0.0.1:$s3_port" "$tmp/rustfs"
) >"$artifacts/rustfs.log" 2>&1 & s3_pid=$!
python - <<'PY'
import os, time, boto3
from botocore.config import Config
config = Config(connect_timeout=.5, read_timeout=1, retries={"max_attempts": 0},
                s3={"addressing_style": "path"})
s3 = boto3.client("s3", endpoint_url=os.environ["DOJ_S3_ENDPOINT"], config=config,
                  region_name=os.environ["DOJ_S3_REGION"])
for i in range(40):
    try:
        s3.create_bucket(Bucket=os.environ["DOJ_S3_BUCKET"])
        break
    except Exception:
        if i == 39:
            raise
        time.sleep(.2)
PY
"$DJ_BAPC_CORE_BIN" migrate
printf '%s\n' "$DJ_BAPC_ADMIN_PASSWORD" | "$DJ_BAPC_CORE_BIN" bootstrap-admin bapc-conformance
psql "$DATABASE_URL" -qX -v ON_ERROR_STOP=1 -f conformance/icpc-fixture.sql
psql "$DATABASE_URL" -qX -v ON_ERROR_STOP=1 -c "UPDATE teams SET user_id=(SELECT id FROM users WHERE username='bapc-conformance') WHERE external_id='team-1'"
"$DJ_BAPC_CORE_BIN" >"$artifacts/core.log" 2>&1 & core_pid=$!
for _ in {1..40}; do curl -fsS "$DJ_BAPC_CORE/healthz" >/dev/null 2>&1 && break; sleep .1; done
python "$root/conformance/clients/bapctools-metadata.py" | tee "$artifacts/metadata.log"
python "$root/conformance/clients/bapctools-problemset.py" | tee "$artifacts/problemset.log"
python "$root/conformance/clients/bapctools-probe.py" | tee "$artifacts/online.log"
