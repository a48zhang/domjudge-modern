#!/usr/bin/env bash
# Loopback HTTPS/WSS front for an already running disposable CDS.
set -euo pipefail
HERE="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
case "${1:-probe}" in
  self-test|probe|hold|native) mode="${1:-probe}" ;;
  *) echo 'Usage: run-resolver-remote.sh [self-test|probe|hold|native]' >&2; exit 2 ;;
esac
scratch="$(mktemp -d)"
front=''
fixture=''
native=''
cleanup() {
  if [[ -n "$native" ]]; then
    kill -- "-$native" 2>/dev/null || true
  fi
  for pid in "$front" "$fixture"; do
    [[ -z "$pid" ]] || kill "$pid" 2>/dev/null || true
  done
  for pid in "$native" "$front" "$fixture"; do
    [[ -z "$pid" ]] || wait "$pid" 2>/dev/null || true
  done
  rm -rf -- "$scratch"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

ready() {
  local f="$1" pid="$2"
  for _ in {1..100}; do
    [[ ! -s "$f" ]] || return 0
    kill -0 "$pid" 2>/dev/null || return 1
    sleep .05
  done
  return 1
}

umask 077
openssl req -x509 -newkey rsa:2048 -nodes -days 1   -subj '/CN=DOMjudge disposable Resolver CA'   -addext 'basicConstraints=critical,CA:TRUE'   -addext 'keyUsage=critical,keyCertSign,cRLSign'   -keyout "$scratch/ca.key" -out "$scratch/ca.pem" 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=localhost'   -keyout "$scratch/leaf.key" -out "$scratch/leaf.csr" 2>/dev/null
cat >"$scratch/leaf.ext" <<'EXT'
basicConstraints=critical,CA:FALSE
extendedKeyUsage=serverAuth
keyUsage=critical,digitalSignature,keyEncipherment
subjectAltName=DNS:localhost
EXT
openssl x509 -req -days 1 -in "$scratch/leaf.csr"   -CA "$scratch/ca.pem" -CAkey "$scratch/ca.key" -CAcreateserial   -extfile "$scratch/leaf.ext" -out "$scratch/leaf.pem" 2>/dev/null
rm -f -- "$scratch/ca.key"

case "$mode" in
  self-test)
    python3 "$HERE/tls/fixture.py" --ready-file "$scratch/fixture-port" &
    fixture=$!
    ready "$scratch/fixture-port" "$fixture"
    upstream="$(cat "$scratch/fixture-port")"
    export DJ_REMOTE_WS_USER=fixture DJ_REMOTE_WS_PASSWORD=disposable-token
    DJ_REMOTE_WS_PATH='/presentation/ws?name=Fixture&uid=01020304&role=presenter&version=1.0'
    ;;
  *) upstream="${DJ_REMOTE_CDS_PORT:?set DJ_REMOTE_CDS_PORT to the disposable CDS port}" ;;
esac

python3 "$HERE/tls/front.py" --port "${DJ_REMOTE_TLS_PORT:-0}" --upstream-port "$upstream"   --certificate "$scratch/leaf.pem" --key "$scratch/leaf.key"   --ready-file "$scratch/tls-port" &
front=$!
ready "$scratch/tls-port" "$front"
port="$(cat "$scratch/tls-port")"
args=(--port "$port" --ca "$scratch/ca.pem")
if [[ "$mode" == self-test || "$mode" == probe ]]; then
  args+=(--path "${DJ_REMOTE_WS_PATH:?set DJ_REMOTE_WS_PATH to the trusted presentation fixture route}")
fi
python3 "$HERE/tls/probe.py" "${args[@]}"

# Optionally send non-secret runtime details to a local orchestration fixture.
if [[ -n "${DJ_REMOTE_TLS_READY_FILE:-}" ]]; then
  ready_stage="$(mktemp "${DJ_REMOTE_TLS_READY_FILE}.XXXXXX")"
  printf '%s\n%s\n' "$port" "$scratch/ca.pem" >"$ready_stage"
  mv -f -- "$ready_stage" "$DJ_REMOTE_TLS_READY_FILE"
fi
case "$mode" in
  self-test)
    wait "$fixture"
    fixture=''
    ;;
  hold) wait "$front" ;;
  native)
    : "${ICPC_RESOLVER_SH:?set ICPC_RESOLVER_SH to the extracted official client}"
    : "${DISPLAY:?start an isolated graphical display for the official Resolver}"
    : "${DJ_REMOTE_RESOLVER_PASSWORD:?set the disposable native client password}"
    url="https://localhost:$port/api/contests/${DJ_REMOTE_CONTEST_ID:-icpc-fixture}"
    export XDG_CACHE_HOME="$scratch/cache"
    mkdir -p "$XDG_CACHE_HOME"
    keytool -importcert -noprompt -storetype PKCS12 -keystore "$scratch/java-roots.p12"       -storepass fixture-trust -alias resolver-local-ca -file "$scratch/ca.pem" >/dev/null 2>&1
    export JAVA_TOOL_OPTIONS="${JAVA_TOOL_OPTIONS:-} -Djavax.net.ssl.trustStore=$scratch/java-roots.p12 -Djavax.net.ssl.trustStorePassword=fixture-trust"
    native_role="${DJ_REMOTE_NATIVE_ROLE:---client}"
    case "$native_role" in
      --client|--presenter) ;;
      *) echo "DJ_REMOTE_NATIVE_ROLE must be --client or --presenter" >&2; exit 2 ;;
    esac
    setsid bash "$ICPC_RESOLVER_SH" "$url" "${DJ_REMOTE_RESOLVER_USER:-resolver}" "$DJ_REMOTE_RESOLVER_PASSWORD" "$native_role" &
    native=$!
    wait "$native"
    native=''
    ;;
esac
