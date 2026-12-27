#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Make the tarballs kinescope.spec builds from, in DIR (default: ~/rpmbuild/SOURCES):
#   kinescope-VERSION.tar.gz         the source tree at HEAD (git archive)
#   kinescope-VERSION-vendor.tar.xz  every crate dependency (cargo vendor), for offline builds
#   gpu-screen-recorder.tar.gz       the engine that Kinescope brings along
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$HOME/rpmbuild/SOURCES}
VERSION=$(sed -n 's/^Version: *//p' "$ROOT/packaging/rpm/kinescope.spec")
mkdir -p "$OUT"
OUT=$(realpath "$OUT")
cd "$ROOT"
git archive --format=tar.gz --prefix="kinescope-$VERSION/" -o "$OUT/kinescope-$VERSION.tar.gz" HEAD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo vendor --quiet --locked --versioned-dirs "$tmp/vendor" >/dev/null
tar -C "$tmp" -cJf "$OUT/kinescope-$VERSION-vendor.tar.xz" vendor
engine/compile.sh --fetch "$OUT/gpu-screen-recorder.tar.gz"
echo "Wrote kinescope-$VERSION.tar.gz, kinescope-$VERSION-vendor.tar.xz and gpu-screen-recorder.tar.gz to $OUT"
