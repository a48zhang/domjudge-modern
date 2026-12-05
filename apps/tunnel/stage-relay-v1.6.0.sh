#!/usr/bin/env bash
# Stage the verified official Linux x86_64-musl relay binary and example.
set -euo pipefail
[[ $# == 2 ]] || { echo "Usage: $0 <official-release.tar.gz> <new-output-directory>" >&2; exit 2; }
archive=$1
destination=$2
here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
printf '%s  %s\n' '273c04f3d7c1d6367276b6b08c84fc573c519233d3bfd6ae826d4b03e8d61167' "$archive" | sha256sum -c
mkdir -- "$destination"
tar -xOzf "$archive" ./iroh-relay > "$destination/iroh-relay"
chmod 0755 -- "$destination/iroh-relay"
install -m 0644 -- "$here/relay-v1.6.0.toml.example" "$destination/relay-v1.6.0.toml.example"
