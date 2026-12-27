#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the .deb for this system (Debian or Ubuntu) from this checkout with
# cargo-deb (its settings are [package.metadata.deb] in crates/app/Cargo.toml):
#   packaging/deb/build.sh deps     install what the build needs (root)
#   packaging/deb/build.sh [DIR]    build into DIR (default: ./out)
# The recording engine uses the system's FFmpeg, which is another one in each
# release. So there is a package for each: …-1~ubuntu24.04_amd64.deb.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. /etc/os-release
if [ "${1:-}" = deps ]; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    # (not in Ubuntu 24.04)
    layer=$(apt-cache search --names-only '^libgtk4-layer-shell-dev$' | cut -d' ' -f1)
    # shellcheck disable=SC2086
    apt-get install -y --no-install-recommends ca-certificates curl git build-essential pkg-config dpkg-dev python3 meson \
        libgtk-4-dev libadwaita-1-dev $layer desktop-file-utils appstream \
        libavcodec-dev libavformat-dev libavfilter-dev libswresample-dev \
        libx11-dev libxcomposite-dev libxrandr-dev libxfixes-dev libxdamage-dev \
        libpulse-dev libva-dev libdrm-dev libcap-dev libwayland-dev libegl-dev libdbus-1-dev libpipewire-0.3-dev libvulkan-dev
    exit 0
fi
OUT=$(realpath -m "${1:-$ROOT/out}")
if ! command -v cargo >/dev/null; then
    [ -f "$HOME/.cargo/env" ] || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
    . "$HOME/.cargo/env"
fi
command -v cargo-deb >/dev/null || cargo install --locked cargo-deb
# Everything that goes in; cargo-deb only packs it.
packaging/build.sh
sed "s|@bindir@|/usr/bin|" data/io.github.nykouu.Kinescope.Service.service.in > target/io.github.nykouu.Kinescope.Service.service
rm -rf target/debian
cargo deb --locked --no-build -p kinescope --deb-revision "1~$ID$VERSION_ID"
deb=$(ls -t target/debian/*.deb | head -n1)
dpkg-deb -I "$deb"
dpkg-deb -c "$deb"
mkdir -p "$OUT"
cp "$deb" "$OUT"/
ls "$OUT"
