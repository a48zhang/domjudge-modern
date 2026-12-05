#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-target/deploy}
case "$out" in /*) ;; *) out="$PWD/$out";; esac
mkdir -p "$out"
target_args=()
target_dir=${CARGO_TARGET_DIR:-target}
if [ -n "${DJ_FC_TARGET:-}" ]; then
    target_args=(--target "$DJ_FC_TARGET")
    target_dir="$target_dir/$DJ_FC_TARGET"
fi
cargo build --locked --release "${target_args[@]}" -p domjudge-server -p domjudge-cds
for app in domjudge-server domjudge-cds; do
    install -m 755 "$target_dir/release/$app" "$out/$app"
    tar -C "$out" -czf "$out/$app.tar.gz" "$app"
done
"$target_dir/release/domjudge-server" openapi > "$out/openapi.json"
printf '%s\n' "$out/domjudge-server.tar.gz" "$out/domjudge-cds.tar.gz" "$out/openapi.json"
