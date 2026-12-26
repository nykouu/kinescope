#!/bin/sh
# Installs Kinescope for this user, to ~/.local. With --remove: takes it away again. Settings and clips stay.
set -eu
cd "$(dirname "$0")/.."
prefix="${HOME:?}/.local"
id=io.github.nykouu.Kinescope
share="${XDG_DATA_HOME:-$prefix/share}"
service="${XDG_DATA_HOME:-$prefix/share}/dbus-1/services/io.github.nykouu.Kinescope.Service.service"

quit() { "$prefix/bin/kinescope-cli" quit 2> /dev/null || true; }

if [ "${1:-}" = --remove ]; then
    quit
    rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/$id.Service.desktop"
    rm -f "$prefix/bin/kinescope" "$prefix/bin/kinescope-overlay" "$prefix/bin/kinescope-service" "$prefix/bin/kinescope-cli" "$service"
    rm -f "$share/applications/$id.desktop" "$share/icons/hicolor/scalable/apps/$id.svg"
    rm -f "$share/icons/hicolor/symbolic/apps/kinescope-tray-symbolic.svg" "$share/icons/hicolor/symbolic/apps/kinescope-tray-recording-symbolic.svg"
    rm -f "$prefix/lib/kinescope/gpu-screen-recorder" "$prefix/lib/kinescope/gsr-kms-server" "$prefix/lib/kinescope/gpu-screen-recorder.LICENSE"
    rmdir "$prefix/lib/kinescope" 2> /dev/null || true
    echo "Removed Kinescope"
    exit
fi

# Puts the overlay above full screen apps
layer=
if pkg-config --exists gtk4-layer-shell-0 2> /dev/null; then
    layer="--features kinescope/layer-shell"
else
    echo "Without gtk4-layer-shell the overlay is an ordinary window. To change that, install it and run this again:"
    echo "  Arch: sudo pacman -S gtk4-layer-shell    Fedora: sudo dnf install gtk4-layer-shell-devel"
fi
# shellcheck disable=SC2086
cargo build --release --locked --workspace $layer
[ -x "$prefix/bin/kinescope-cli" ] && quit
mkdir -p "$prefix/bin" "$(dirname "$service")"
install -m755 target/release/kinescope target/release/kinescope-overlay target/release/kinescope-service target/release/kinescope-cli "$prefix/bin/"
sed "s|@bindir@|$prefix/bin|" data/io.github.nykouu.Kinescope.Service.service.in > "$service"
install -Dm644 "data/icons/$id.svg" "$share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 -t "$share/icons/hicolor/symbolic/apps" data/icons/symbolic/*.svg
mkdir -p "$share/applications"
# The menu may not have ~/.local/bin on its path.
sed "s|^Exec=.*|Exec=\"$prefix/bin/kinescope\"|" "data/$id.desktop" > "$share/applications/$id.desktop"
update-desktop-database "$share/applications" 2> /dev/null || true
gtk-update-icon-cache -q "$share/icons/hicolor" 2> /dev/null || true
echo "Installed. Kinescope is in the app menu now."
[ -x "$prefix/lib/kinescope/gpu-screen-recorder" ] || echo "Next: engine/build.sh builds the recording engine"
