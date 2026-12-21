#!/usr/bin/env bash
# Builds the release archive and checksums consumed by installers
# (including Nebula) from GitHub Releases.
#
# Usage: scripts/package.sh
# Output: dist/alloy-fm-<version>-<arch>-linux.tar.gz and dist/SHA256SUMS
set -euo pipefail

cd "$(dirname "$0")/.."

version=$(awk -F'"' '/^version = /{print $2; exit}' Cargo.toml)
arch=$(uname -m)
name="alloy-fm-${version}-${arch}-linux"
dist="dist"
stage="$dist/$name"

cargo build --release

rm -rf "$stage"
mkdir -p "$stage"
install -m755 target/release/alloy-fm "$stage/alloy-fm"
install -m644 assets/org.alloyfm.Alloy.desktop "$stage/org.alloyfm.Alloy.desktop"
install -m644 assets/org.alloyfm.Alloy.svg "$stage/org.alloyfm.Alloy.svg"
install -m644 README.md "$stage/README.md"

tar -C "$dist" -czf "$dist/$name.tar.gz" "$name"
(
  cd "$dist"
  sha256sum "$name.tar.gz" >SHA256SUMS
)

echo "$dist/$name.tar.gz"
