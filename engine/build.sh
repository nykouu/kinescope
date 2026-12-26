#!/bin/sh
# Builds Kinescope's own GPU Screen Recorder and installs it for this user.
# An installed GPU Screen Recorder is left alone.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
# Git checks that what it downloads matches this ID.
commit=b54d244b230499cf25c71734dc33b9890790453a
cache="${XDG_CACHE_HOME:-${HOME:?}/.cache}/kinescope/engine"
source="$cache/source"
build="$cache/build"
target="${KINESCOPE_ENGINE_TARGET:-${HOME:?}/.local/lib/kinescope}"

say() { printf '\n%s\n' "$*"; }

# Everything that's missing, in one go
missing=
for tool in git meson ninja cc pkg-config; do command -v "$tool" > /dev/null || missing="$missing $tool"; done
if command -v pkg-config > /dev/null; then
    for lib in libavcodec libavformat libavutil libavfilter libswresample x11 xcomposite xrandr xfixes xdamage libpulse \
        libva libva-drm libdrm libcap wayland-egl wayland-client wayland-scanner dbus-1 libpipewire-0.3 libspa-0.2 vulkan; do
        pkg-config --exists "$lib" || missing="$missing $lib"
    done
fi
if [ -n "$missing" ]; then
    echo "Missing:$missing"
    echo "  Arch:   sudo pacman -S --needed base-devel git meson ffmpeg libxcomposite libxrandr libxfixes libxdamage libpulse libva libdrm libcap wayland dbus pipewire vulkan-headers vulkan-icd-loader"
    echo "  Fedora: sudo dnf install gcc git meson ffmpeg-devel libXcomposite-devel libXrandr-devel libXfixes-devel libXdamage-devel pulseaudio-libs-devel libva-devel libdrm-devel libcap-devel wayland-devel dbus-devel pipewire-devel vulkan-loader-devel vulkan-headers"
    echo "  Debian: sudo apt install build-essential git meson libavcodec-dev libavformat-dev libavfilter-dev libswresample-dev libxcomposite-dev libxrandr-dev libxfixes-dev libxdamage-dev libpulse-dev libva-dev libdrm-dev libcap-dev libwayland-dev libegl-dev libdbus-1-dev libpipewire-0.3-dev libvulkan-dev"
    exit 1
fi

# Fetched and patched again only when the version or the patch changes
stamp="$commit $(cksum < "$here/kinescope.patch")"
if [ "$(cat "$cache/stamp" 2> /dev/null || true)" != "$stamp" ]; then
    say "Downloading GPU Screen Recorder"
    mkdir -p "$source"
    git -C "$source" init -q
    git -C "$source" fetch -q --depth 1 https://repo.dec05eba.com/gpu-screen-recorder "$commit" ||
        git -C "$source" fetch -q https://repo.dec05eba.com/gpu-screen-recorder
    git -C "$source" checkout -q -f "$commit"
    git -C "$source" apply --whitespace=nowarn "$here/kinescope.patch"
    echo "$stamp" > "$cache/stamp"
fi

say "Building"
[ -f "$build/build.ninja" ] || meson setup "$build" "$source" --buildtype=release \
    -Dsystemd=false -Dcapabilities=false -Dnvidia_suspend_fix=false > "$cache/setup.log" 2>&1 || { tail -20 "$cache/setup.log"; exit 1; }
ninja -C "$build" > "$cache/build.log" 2>&1 || {
    grep -m 5 -A 3 'error' "$cache/build.log" || tail -20 "$cache/build.log"
    echo "The build failed. All of it is in $cache/build.log"
    exit 1
}

mkdir -p "$target"
for program in gpu-screen-recorder gsr-kms-server; do
    # Under a new name first: the old one may be running. Unchanged ones stay, so the helper keeps its rights.
    cmp -s "$build/$program" "$target/$program" && continue
    install -m755 "$build/$program" "$target/$program.new"
    mv -f "$target/$program.new" "$target/$program"
done
install -m644 "$source/LICENSE" "$target/gpu-screen-recorder.LICENSE"
say "Installed $target/gpu-screen-recorder"
echo "The build files take up $(du -sh "$cache" | cut -f1) in $cache and can be deleted."
