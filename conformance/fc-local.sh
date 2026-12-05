#!/usr/bin/env bash
# Verify the FC listener contract with two real, disposable local PostgreSQL databases.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
server=${DJ_SERVER_BIN:-"$PWD/target/debug/domjudge-server"}
cds=${DJ_CDS_BIN:-"$PWD/target/debug/domjudge-cds"}
: "${DJ_PG_BIN:?point DJ_PG_BIN at the PostgreSQL program directory}"
work=$(mktemp -d)
core_pid= cds_pid= pg_running=
cleanup() {
  for pid in "$core_pid" "$cds_pid"; do
    if [[ -n "$pid" ]]; then kill -TERM "$pid" 2>/dev/null || true; wait "$pid" || true; fi
  done
  if [[ -n "$pg_running" ]]; then "$DJ_PG_BIN/pg_ctl" -D "$work/db" -m fast -w stop >/dev/null || true; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
read -r db_port core_port cds_port < <(python3 - <<'PY'
import socket
sockets = [socket.socket() for _ in range(3)]
for sock in sockets:
    sock.bind(("127.0.0.1", 0))
print(*(sock.getsockname()[1] for sock in sockets))
PY
)
"$DJ_PG_BIN/initdb" -D "$work/db" -U fixture --no-locale -E UTF8 --auth=trust >"$work/init.log"
"$DJ_PG_BIN/pg_ctl" -D "$work/db" -l "$work/db.log" -o "-h 127.0.0.1 -p $db_port -k ''" -w start >/dev/null
pg_running=1
dsn="postgresql://fixture@127.0.0.1:$db_port"
for database in core cds; do
  "$DJ_PG_BIN/psql" -X -v ON_ERROR_STOP=1 "$dsn/postgres" -qc "CREATE DATABASE $database"
done
export DATABASE_URL="$dsn/core" CDS_DATABASE_URL="$dsn/cds"
export DOMJUDGE_JWT_SECRET=$(python3 -c 'import secrets;print(secrets.token_hex(32))')
export CDS_ADMIN_TOKEN=$(python3 -c 'import secrets;print(secrets.token_hex(25))')
export CDS_WEBHOOK_TOKEN=$(python3 -c 'import secrets;print(secrets.token_hex(25))')
export DJ_FC_CORE_URL="http://127.0.0.1:$core_port" DJ_FC_CDS_URL="http://127.0.0.1:$cds_port"
export CDS_PUBLIC_SOURCE="$DJ_FC_CORE_URL/api/ccs/contests/icpc-fixture"
"$server" migrate
"$DJ_PG_BIN/psql" -X -v ON_ERROR_STOP=1 "$DATABASE_URL" -q -f conformance/icpc-fixture.sql
env -u DOMJUDGE_BIND FC_CUSTOM_LISTEN_PORT="$core_port" "$server" >"$work/core.log" 2>&1 & core_pid=$!
env -u CDS_BIND -u CDS_RESTRICTED_SOURCE -u CDS_PUBLIC_SOURCE_AUTH -u CDS_RECORDINGS_DIR \
  CDS_CONTEST_ID=icpc-fixture FC_CUSTOM_LISTEN_PORT="$cds_port" "$cds" >"$work/cds.log" 2>&1 & cds_pid=$!
for endpoint in "$DJ_FC_CORE_URL" "$DJ_FC_CDS_URL"; do
  for i in {1..80}; do
    if curl -fsS --max-time 1 "$endpoint/healthz" >/dev/null 2>&1; then break; fi
    sleep .15
  done
done
if ! python3 conformance/fc_ports.py; then
  tail -40 "$work/core.log" "$work/cds.log" >&2
  exit 1
fi
[[ $("$DJ_PG_BIN/psql" -XAt "$CDS_DATABASE_URL" -c "SELECT to_regclass('cds_entities') IS NOT NULL AND to_regclass('judgings') IS NULL") == t ]]
[[ $("$DJ_PG_BIN/psql" -XAt "$DATABASE_URL" -c "SELECT to_regclass('judgings') IS NOT NULL") == t ]]
echo 'FC_LISTENERS_AND_INDEPENDENT_PG_SCHEMAS_OK'
