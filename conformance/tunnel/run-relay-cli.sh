#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
: "${DJ_TUNNEL_BIN:?absolute path to the built domjudge-tunnel wrapper}"
: "${DJ_IROH_RELAY_BIN:?absolute path to the official iroh-relay 1.6.0 binary}"
export DJ_RELAY_CLI_FIXTURE
DJ_RELAY_CLI_FIXTURE="$(mktemp -d)"
trap 'rm -rf -- "$DJ_RELAY_CLI_FIXTURE"' EXIT
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=Temporary relay CLI fixture CA' \
  -addext 'basicConstraints=critical,CA:TRUE' \
  -keyout "$DJ_RELAY_CLI_FIXTURE/ca.key" -out "$DJ_RELAY_CLI_FIXTURE/ca.pem" >/dev/null 2>&1
openssl req -newkey rsa:2048 -nodes -subj '/CN=127.0.0.1' \
  -keyout "$DJ_RELAY_CLI_FIXTURE/leaf.key" -out "$DJ_RELAY_CLI_FIXTURE/leaf.csr" >/dev/null 2>&1
printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=serverAuth' \
  'subjectAltName=IP:127.0.0.1' > "$DJ_RELAY_CLI_FIXTURE/leaf.ext"
openssl x509 -req -in "$DJ_RELAY_CLI_FIXTURE/leaf.csr" -CA "$DJ_RELAY_CLI_FIXTURE/ca.pem" \
  -CAkey "$DJ_RELAY_CLI_FIXTURE/ca.key" -CAcreateserial -days 1 \
  -extfile "$DJ_RELAY_CLI_FIXTURE/leaf.ext" -out "$DJ_RELAY_CLI_FIXTURE/leaf.pem"
openssl x509 -in "$DJ_RELAY_CLI_FIXTURE/ca.pem" -outform DER -out "$DJ_RELAY_CLI_FIXTURE/ca.der"
if ! cargo test --locked -p domjudge-tunnel --test relay_cli -- --ignored --nocapture; then
  if [[ -f "$DJ_RELAY_CLI_FIXTURE/relay.log" ]]; then cat "$DJ_RELAY_CLI_FIXTURE/relay.log" >&2; fi
  exit 1
fi
