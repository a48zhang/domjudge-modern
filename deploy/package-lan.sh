#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-target/domjudge-lan.tar.gz}
case "$out" in /*) ;; *) out="$PWD/$out";; esac
mkdir -p "$(dirname "$out")"
cargo build --locked --release -p domjudge-server -p domjudge-runner-app
npm --prefix web ci
npm --prefix web run api:from-server -- ../target/release/domjudge-server
VITE_API_BASE= VITE_CDS_API_BASE= VITE_ENABLE_MOCKS=false npm --prefix web run build
bundle=$(mktemp -d)
trap 'rm -rf -- "$bundle"' EXIT
install -m 755 target/release/domjudge-server "$bundle/domjudge-server"
install -m 755 target/release/domjudge-runner "$bundle/domjudge-runner"
cp -R web/dist "$bundle/web"
cp deploy/compose.yaml deploy/lan.md "$bundle/"
cp -R deploy/lan-managed "$bundle/"
tar -C "$bundle" -czf "$out" .
printf '%s\n' "$out"
