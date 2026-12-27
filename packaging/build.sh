#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds everything that goes into a package, for install.sh to put in place:
#   packaging/build.sh [ENGINE_TARBALL] [CARGO OPTIONS]
set -eu
cd "$(dirname "$0")/.."
tarball=
case "${1:-}" in *.tar.gz) tarball=$1; shift ;; esac
# Puts the overlay above full screen apps, where the system has it. Without it, the overlay is a window.
if pkg-config --exists gtk4-layer-shell-0; then
    set -- "$@" --features kinescope/layer-shell
else
    echo "No gtk4-layer-shell: the overlay will be an ordinary window"
fi
cargo build --release --locked --workspace "$@"
# shellcheck disable=SC2086
engine/compile.sh target/engine $tarball
