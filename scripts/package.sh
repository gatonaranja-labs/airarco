#!/usr/bin/env bash
# Assemble a clean archive from a compiled binary and the checked-in artwork.
set -euo pipefail
cd "$(dirname "$0")/.."
binary="${1:-target/release/airarco}"
[[ $(uname -m) == x86_64 ]]
"$binary" --version
mkdir -p dist
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
dest="$work/AirArco"
install -Dm755 "$binary" "$dest/bin/airarco"
install -m755 install.sh "$dest/"
install -m644 LICENSE README.md CONTRIBUTING.md "$dest/"
cp -R assets "$dest/"
cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-unknown-linux-gnu > "$work/metadata.json"
python3 scripts/notices.py "$work/metadata.json" "$dest/THIRD-PARTY.txt"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf dist/airarco-linux-x86_64.tar.gz AirArco
install -m755 install.sh dist/
(cd dist && sha256sum airarco-linux-x86_64.tar.gz install.sh > SHA256SUMS)
