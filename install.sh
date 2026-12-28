#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Put a built Kinescope in place, for packages:
#
#   ./install.sh --destdir DIR --prefix /usr [--without-engine]
#
# Builds nothing (packaging/build.sh does). To install it just for yourself,
# use scripts/install-local.sh and engine/build.sh.
set -eu

ID=io.github.nykouu.Kinescope
HERE=$(cd "$(dirname "$0")" && pwd)
PREFIX=/usr/local
DESTDIR=""
ENGINE=1

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) PREFIX=$2; shift ;;
        --destdir) DESTDIR=$2; shift ;;
        --without-engine) ENGINE=0 ;;
        -h|--help) sed -n '3,9p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "install.sh: unknown option: $1 (try --help)" >&2; exit 1 ;;
    esac
    shift
done

BUILT="${CARGO_TARGET_DIR:-$HERE/target}/release"
PROGRAMS="kinescope kinescope-cli kinescope-overlay kinescope-service"
for program in $PROGRAMS; do
    [ -x "$BUILT/$program" ] || { echo "install.sh: build first: packaging/build.sh" >&2; exit 1; }
done
[ $ENGINE = 0 ] || [ -x "$HERE/target/engine/gpu-screen-recorder" ] || { echo "install.sh: build first: engine/compile.sh target/engine" >&2; exit 1; }
SHARE="$DESTDIR$PREFIX/share"
LIB="$DESTDIR$PREFIX/lib"

for program in $PROGRAMS; do
    install -D -m 0755 "$BUILT/$program" "$DESTDIR$PREFIX/bin/$program"
done
# The desktop's message bus starts the service when something needs it.
install -d "$SHARE/dbus-1/services"
sed "s|@bindir@|$PREFIX/bin|" "$HERE/data/$ID.Service.service.in" > "$SHARE/dbus-1/services/$ID.Service.service"
chmod 0644 "$SHARE/dbus-1/services/$ID.Service.service"
install -D -m 0644 "$HERE/data/$ID.desktop" "$SHARE/applications/$ID.desktop"
install -D -m 0644 "$HERE/data/$ID.metainfo.xml" "$SHARE/metainfo/$ID.metainfo.xml"
install -D -m 0644 "$HERE/data/icons/$ID.svg" "$SHARE/icons/hicolor/scalable/apps/$ID.svg"
for size in 64 128 256 512; do
    install -D -m 0644 "$HERE/data/icons/hicolor/${size}x${size}/apps/$ID.png" "$SHARE/icons/hicolor/${size}x${size}/apps/$ID.png"
done
for icon in "$HERE"/data/icons/symbolic/*.svg; do
    install -D -m 0644 "$icon" "$SHARE/icons/hicolor/symbolic/apps/$(basename "$icon")"
done
# What finds the person in the camera's picture is by Google.
install -D -m 0644 "$HERE/crates/service/model/LICENSE" "$LIB/kinescope/person-model.LICENSE"
if [ $ENGINE = 1 ]; then
    install -D -m 0755 "$HERE/target/engine/gpu-screen-recorder" "$LIB/kinescope/gpu-screen-recorder"
    install -D -m 0755 "$HERE/target/engine/gsr-kms-server" "$LIB/kinescope/gsr-kms-server"
    install -D -m 0644 "$HERE/target/engine/gpu-screen-recorder.LICENSE" "$LIB/kinescope/gpu-screen-recorder.LICENSE"
fi
