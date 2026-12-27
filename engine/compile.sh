#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds Kinescope's own GPU Screen Recorder for a package (engine/build.sh is
# the one for yourself):
#   engine/compile.sh DIR [TARBALL]     build into DIR
#   engine/compile.sh --fetch TARBALL   only download the source
# Without a tarball it downloads one. DIR gets the program, its helper for
# recording displays by name, and its licence. It uses the system's FFmpeg, so
# it only fits the system it was built on.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
# 6.2.4
commit=b54d244b230499cf25c71734dc33b9890790453a
sum=6b2c7a07933a9411ad13a4293b295fd6c754c52cd943530d237a925cb29644a832e6e384461bb90ea4a2e42b9b13b0fd41ce712471ef8c6ac89de03555a18d33

fetch() {
    echo "$sum  $1" | sha512sum -c --status 2>/dev/null && return
    curl -fsSL --retry 5 --retry-all-errors -o "$1" https://dec05eba.com/snapshot/gpu-screen-recorder.git.r1581.b54d244.tar.gz
    echo "$sum  $1" | sha512sum -c
}

if [ "${1:-}" = --fetch ]; then
    fetch "${2:?usage: $0 --fetch TARBALL}"
    exit 0
fi
out=$(realpath -m "${1:?usage: $0 DIR [TARBALL]}")
mkdir -p "$out"
tarball=${2:-$out/source.tar.gz}
fetch "$tarball"
tarball=$(realpath "$tarball")

work=$(mktemp -d)
trap 'rm -rf "${work:?}"' EXIT
mkdir "$work/source"
# (this one has no folder around everything)
tar -xzf "$tarball" -C "$work/source"
patch -s -d "$work/source" -p1 < "$here/kinescope.patch"
# The same build everywhere, whatever the system's own flags for packages are
unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS
meson setup "$work/build" "$work/source" --buildtype=release --wrap-mode=nodownload \
    -Dsystemd=false -Dcapabilities=false -Dnvidia_suspend_fix=false
ninja -C "$work/build"

for program in gpu-screen-recorder gsr-kms-server; do
    install -m 0755 "$work/build/$program" "$out/$program"
    strip "$out/$program"
done
install -m 0644 "$work/source/LICENSE" "$out/gpu-screen-recorder.LICENSE"
# (it refuses to run as root)
[ "$(id -u)" = 0 ] || "$out/gpu-screen-recorder" --version
echo "Built $out/gpu-screen-recorder"
