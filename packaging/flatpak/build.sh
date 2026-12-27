#!/bin/sh
# Builds the Flatpak. Everything it needs comes from Flathub and GitHub.
#   packaging/flatpak/build.sh            build and install it for this user
#   packaging/flatpak/build.sh --bundle   write kinescope.flatpak, a file to share
set -eu
cd "$(dirname "$0")"
id=io.github.nykouu.Kinescope
flathub=https://dl.flathub.org/repo/flathub.flatpakrepo
work="${XDG_CACHE_HOME:-${HOME:?}/.cache}/kinescope/flatpak"

if command -v flatpak-builder > /dev/null; then
    builder=flatpak-builder
elif flatpak info org.flatpak.Builder > /dev/null 2>&1; then
    builder="flatpak run org.flatpak.Builder"
else
    echo "flatpak-builder is missing. Install it from your system, or with:"
    echo "  flatpak install flathub org.flatpak.Builder"
    exit 1
fi

mkdir -p "$work"
flatpak remote-add --user --if-not-exists flathub "$flathub"
$builder --user --force-clean --install-deps-from=flathub --ccache \
    --state-dir="$work/state" --repo="$work/repo" "$work/app" "$id.yml"

if [ "${1:-}" = --bundle ]; then
    flatpak build-bundle --runtime-repo="$flathub" "$work/repo" kinescope.flatpak "$id"
    echo "Wrote $(pwd)/kinescope.flatpak. Install it with: flatpak install --user kinescope.flatpak"
else
    flatpak remote-add --user --if-not-exists --no-gpg-verify kinescope-local "$work/repo"
    flatpak install --user -y --reinstall kinescope-local "$id"
    echo "Installed. Kinescope is in the app menu now."
fi
