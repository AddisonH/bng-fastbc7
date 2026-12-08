#!/usr/bin/env bash
# Builds the release library and packages it with its licenses into dist/.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["packages"][0]["version"])')
name=bng-tune-$version-x86_64-linux

cargo build --release --locked
lib=target/release/libbng_tune.so

# The game runs in the Steam Linux Runtime on the host's glibc; keep the requirement low.
max_glibc=$(objdump -T "$lib" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
echo "highest glibc symbol version: $max_glibc"

python3 scripts/third-party-licenses.py > THIRD-PARTY-LICENSES.md

rm -rf "dist/$name" "dist/$name.tar.gz"
mkdir -p "dist/$name"
cp "$lib" install.sh README.md LICENSE-MIT LICENSE-APACHE THIRD-PARTY-LICENSES.md "dist/$name/"
(cd mod && zip -qrX "../dist/$name/bng_tune.zip" ui)
tar -C dist -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "dist/$name.tar.gz"
cat "dist/$name.tar.gz.sha256"
