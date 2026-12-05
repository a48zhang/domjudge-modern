#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

usage() {
  cat <<'HELP'
Usage: conformance/run-local.sh MODE

  unit          Run the Rust workspace's ordinary tests (default).
  identity-pg   IDENTITY_TEST_DATABASE_URL: empty disposable PostgreSQL DB.
  problems-pg   DJ_PG_URL: disposable DB with permission to create schemas.
  contest-pg    DJ_CONTEST_TEST_DATABASE_URL: empty disposable PostgreSQL DB; needs psql.
  judging-pg    DJ_JUDGING_TEST_URL: empty disposable PostgreSQL DB; needs psql.
  cds-pg        CDS_TEST_DATABASE_URL: empty disposable PostgreSQL DB.
  control-pg    DATABASE_URL: empty disposable PostgreSQL DB; starts an isolated HTTP smoke server.
  control-s3    As control-pg, plus DOJ_S3_BUCKET, provider credentials and optional
                DOJ_S3_REGION / DOJ_S3_ENDPOINT; uploads and reads a synthetic ICPC ZIP.
  isolate       Real sandbox smoke on a provisioned judgehost, with
                DOJ_RUN_ISOLATE_SMOKE=1 and DOJ_BOX_ID_BASE explicitly set.

DB modes create fixtures and may leave rows in the supplied databases.
Use fresh test databases; the script never deletes or resets a database.
HELP
}

server_bin() {
  if [[ -n "${DJ_SERVER_BIN:-}" ]]; then
    [[ -x "$DJ_SERVER_BIN" ]] || { printf '%s\n' 'DJ_SERVER_BIN is not executable.' >&2; return 1; }
    printf '%s\n' "$DJ_SERVER_BIN"
    return
  fi
  cargo build --quiet -p domjudge-server --bin domjudge-server --message-format=json |
    python3 -c 'import json, sys
for line in sys.stdin:
    message = json.loads(line)
    if message.get("reason") == "compiler-message":
        rendered = message["message"].get("rendered")
        if rendered:
            sys.stderr.write(rendered)
    if message.get("reason") == "compiler-artifact" and message.get("target", {}).get("name") == "domjudge-server" and message.get("executable"):
        print(message["executable"])'
}

migrate_fixture_db() {
  local migration args=()
  for migration in migrations/*.sql; do
    args+=(-f "$migration")
  done
  psql -X -v ON_ERROR_STOP=1 --single-transaction -d "$1" "${args[@]}"
}

control_plane() (
  local mode="$1" server port log pid
  : "${DATABASE_URL:?set DATABASE_URL to an empty disposable PostgreSQL database}"
  if [[ "$mode" == control-s3 || "${DJ_SMOKE_S3:-0}" == 1 ]]; then
    : "${DOJ_S3_BUCKET:?set DOJ_S3_BUCKET to a test bucket}"
    export DJ_SMOKE_S3=1
  fi
  server="$(server_bin)"
  [[ -n "$server" ]] || { printf '%s\n' 'Cargo did not report a domjudge-server executable.' >&2; return 1; }
  log="$(mktemp)"
  pid=''
  trap 'if [[ -n "$pid" ]]; then kill -TERM "$pid" 2>/dev/null || true; wait "$pid" || true; fi; rm -f -- "$log"' EXIT

  export DOMJUDGE_JWT_SECRET
  DOMJUDGE_JWT_SECRET="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
  export DJ_SMOKE_ADMIN_PASSWORD
  DJ_SMOKE_ADMIN_PASSWORD="$(python3 -c 'import secrets; print(secrets.token_urlsafe(32))')"
  port="${DJ_SMOKE_PORT:-$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')}"
  export DOMJUDGE_BIND="127.0.0.1:$port"
  export DJ_SMOKE_BASE="http://$DOMJUDGE_BIND"

  "$server" migrate
  printf '%s\n' "$DJ_SMOKE_ADMIN_PASSWORD" | "$server" bootstrap-admin smoke-admin
  "$server" >"$log" 2>&1 &
  pid=$!

  if ! python3 - <<'PY'
import os
import time
import urllib.request
deadline = time.monotonic() + 15
while time.monotonic() < deadline:
    try:
        with urllib.request.urlopen(os.environ["DJ_SMOKE_BASE"] + "/healthz", timeout=1) as r:
            if r.status == 204:
                break
    except OSError:
        time.sleep(.2)
else:
    raise SystemExit("test control plane did not become ready")
PY
  then
    cat -- "$log" >&2
    return 1
  fi
  python3 conformance/control_plane.py
  if [[ "${DJ_SMOKE_HISTORY:-0}" == 1 ]]; then
    python3 conformance/history-import.py
  fi
  if [[ "${DJ_SMOKE_HEARTBEAT:-0}" == 1 ]]; then
    python3 conformance/judgehost-heartbeat.py
  fi
)

case "${1:-unit}" in
  unit)
    cargo test --workspace
    ;;
  identity-pg)
    : "${IDENTITY_TEST_DATABASE_URL:?set IDENTITY_TEST_DATABASE_URL}"
    cargo test -p identity --test http -- --ignored
    ;;
  problems-pg)
    : "${DJ_PG_URL:?set DJ_PG_URL}"
    cargo test -p domjudge-problems --test http -- --ignored
    ;;
  contest-pg)
    : "${DJ_CONTEST_TEST_DATABASE_URL:?set DJ_CONTEST_TEST_DATABASE_URL}"
    migrate_fixture_db "$DJ_CONTEST_TEST_DATABASE_URL"
    cargo test -p contest --test pg_http -- --ignored
    ;;
  judging-pg)
    : "${DJ_JUDGING_TEST_URL:?set DJ_JUDGING_TEST_URL}"
    migrate_fixture_db "$DJ_JUDGING_TEST_URL"
    psql -X -v ON_ERROR_STOP=1 -d "$DJ_JUDGING_TEST_URL" -f modules/judging/tests/leases.sql
    cargo test -p domjudge-judging --test api -- --ignored
    ;;
  cds-pg)
    : "${CDS_TEST_DATABASE_URL:?set CDS_TEST_DATABASE_URL}"
    cargo test -p cds --test cds -- --ignored
    ;;
  control-pg|control-s3)
    control_plane "$1"
    ;;
  isolate)
    [[ "${DOJ_RUN_ISOLATE_SMOKE:-}" == 1 ]] || { printf '%s\n' 'Set DOJ_RUN_ISOLATE_SMOKE=1 on the dedicated judgehost.' >&2; exit 2; }
    : "${DOJ_BOX_ID_BASE:?reserve four consecutive unused isolate box IDs}"
    [[ -f /sys/fs/cgroup/cgroup.controllers ]] || { printf '%s\n' 'The judgehost needs a mounted cgroups v2 hierarchy.' >&2; exit 2; }
    command -v "${DOJ_ISOLATE:-isolate}" >/dev/null
    cargo test -p domjudge-runner --test isolate_smoke -- --ignored
    ;;
  -h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
