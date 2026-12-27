#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build Kinescope-VERSION-ARCH.AppImage with quick-sharun (pkgforge-dev's
# Anylinux-AppImages). It bundles every library Kinescope uses, glibc and its
# dynamic loader included, so the AppImage doesn't depend on the host's C
# library and runs on old and new distributions alike.
#
#   packaging/appimage/build.sh [OUTDIR]
#
# Run it as root in an Arch Linux container with the build dependencies
# installed (see the appimage job in .github/workflows/packages.yml): it
# installs Kinescope into /usr first, because quick-sharun collects files
# from the system. All of its programs are inside: the first word chooses
# another one than the window, as in Kinescope.AppImage kinescope-cli status.
# FFmpeg comes along too, and the engine that was built with it.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/target/appimage}
ARCH=$(uname -m)
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)
WORK="$ROOT/target/appimage-work"
ID=io.github.nykouu.Kinescope
# A pinned revision; quick-sharun pins the tools it downloads by checksum.
QS_REV=1a5594c7f47ec5cb46ce70f6e11b5c5781f17f5f

"$ROOT/packaging/build.sh"
"$ROOT/install.sh" --prefix /usr

rm -rf "$WORK"
mkdir -p "$WORK" "$OUT"
cd "$WORK"
TOOLS="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$QS_REV/useful-tools"
wget -q -O quick-sharun "$TOOLS/quick-sharun.sh"
wget -q -O get-debloated-pkgs "$TOOLS/get-debloated-pkgs.sh"
chmod +x quick-sharun get-debloated-pkgs
# Slimmed-down Mesa (no 165 MB LLVM), ICU and GTK from the same project.
# (not its FFmpeg, which has no encoders)
./get-debloated-pkgs --add-common --prefer-nano

export ICON=/usr/share/icons/hicolor/256x256/apps/$ID.png
export DESKTOP=/usr/share/applications/$ID.desktop
export OUTPATH="$OUT"
export OUTNAME="Kinescope-$VERSION-$ARCH.AppImage"
# Video players (GStreamer), drawing (OpenGL and Vulkan) and the screen
# (PipeWire) are loaded while running.
export DEPLOY_GSTREAMER=1 DEPLOY_OPENGL=1 DEPLOY_VULKAN=1 DEPLOY_PIPEWIRE=1
./quick-sharun /usr/bin/kinescope /usr/bin/kinescope-overlay /usr/bin/kinescope-service /usr/bin/kinescope-cli \
    /usr/lib/kinescope/gpu-screen-recorder /usr/bin/ffmpeg /usr/bin/ffprobe /usr/bin/pw-dump
echo 'KINESCOPE_ENGINE=${SHARUN_DIR}/bin/gpu-screen-recorder' >> AppDir/.env
./AppDir/bin/ffmpeg -hide_banner -encoders | grep -E 'libx264|h264_nvenc'
./quick-sharun --make-appimage
# Starts it under a virtual display and fails the build if it crashes.
./quick-sharun --test "$OUT/$OUTNAME"
echo "Built $OUT/$OUTNAME"
