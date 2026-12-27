#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Install the package built for this system from DIR and check that it runs:
#   packaging/ci/install-test.sh DIR
# Run as root in a fresh container of the target system (the Packages
# workflow does this for each distribution). All programs must find all of
# their libraries, the recording engine must know Kinescope's formats, the
# message bus must start the service when it is asked for, and the app must open under a virtual display.
set -eu
DIR=${1:?usage: $0 DIR}
. /etc/os-release
echo "== $PRETTY_NAME"
case " $ID ${ID_LIKE:-} " in
    *" arch "*)
        pacman -Syu --noconfirm
        pacman -U --noconfirm "$DIR"/*.pkg.tar.zst
        pacman -S --noconfirm --needed xorg-server-xvfb dbus libcap ;;
    *" debian "*|*" ubuntu "*)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        apt-get install -y "$(realpath "$DIR"/*.deb)"
        apt-get install -y --no-install-recommends xvfb dbus libcap2-bin ;;
    *" fedora "*)
        dnf install -y "$DIR"/*.rpm
        # (what every Fedora desktop has; Fedora 43's container lacks it, and
        # GTK aborts without libGLESv2.so.2)
        dnf install -y xorg-x11-server-Xvfb libglvnd-gles mesa-dri-drivers dbus-daemon libcap ;;
    *" suse "*|*" opensuse "*)
        # openSUSE's download server often times out; it recovers in minutes.
        for try in 1 2 3 4 5 6; do
            zypper --non-interactive refresh && break
            echo "try $try failed; waiting"
            sleep 90
        done
        zypper --non-interactive --no-gpg-checks install --force-resolution --allow-unsigned-rpm "$DIR"/*.rpm
        zypper --non-interactive install xorg-x11-server-Xvfb dbus-1-daemon libcap-progs ;;
    *) echo "no installer for $ID" >&2; exit 1 ;;
esac
engine=/usr/lib/kinescope/gpu-screen-recorder
helper=/usr/lib/kinescope/gsr-kms-server
for program in /usr/bin/kinescope /usr/bin/kinescope-cli /usr/bin/kinescope-overlay /usr/bin/kinescope-service "$engine" "$helper"; do
    [ -x "$program" ] || { echo "$program: not installed" >&2; exit 1; }
    if ldd "$program" | grep "not found"; then
        echo "$program: libraries missing" >&2
        exit 1
    fi
done
for program in kinescope kinescope-cli kinescope-overlay kinescope-service; do "$program" --version; done
# (it refuses to run as root)
user() { setpriv --reuid=65534 --regid=65534 --clear-groups "$@"; }
user "$engine" --version
user "$engine" --help 2>&1 | grep -q pcm_s24 || { echo "the engine lacks Kinescope's changes" >&2; exit 1; }
getcap "$helper" | grep -q cap_sys_admin || { echo "$helper: lacks its right" >&2; exit 1; }
# The editor needs an encoder on computers without an NVIDIA card. Fedora and
# openSUSE leave out x264, but have this one, with the options from cut.rs.
if ! ffmpeg -hide_banner -encoders | grep ' libx264 '; then
    ffmpeg -v error -f lavfi -i testsrc2=s=1920x1080:r=60:d=2 -c:v libopenh264 -b:v 5000k -maxrate 7000k -bufsize 10000k -pix_fmt yuv420p small.mp4
    ffmpeg -v error -f lavfi -i testsrc2=s=2560x1440:r=60:d=2 -c:v libopenh264 -b:v 40M exact.mp4
    ls -l small.mp4 exact.mp4
fi

HOME=$(mktemp -d)
XDG_RUNTIME_DIR=$(mktemp -d)
export HOME XDG_RUNTIME_DIR
chmod 700 "$XDG_RUNTIME_DIR"
# Nobody has started the service: the bus has to.
dbus-run-session -- sh -ec 'kinescope-cli status; kinescope-cli settings > settings; grep -q mic_muted settings; kinescope-cli quit'

# Still running when the timeout stopped it (124) means it started.
Xvfb :99 -screen 0 1280x800x24 > /dev/null 2>&1 &
display=$!
sleep 2
code=0
DISPLAY=:99 timeout 20 dbus-run-session -- kinescope > log 2>&1 || code=$?
kill "$display" 2>/dev/null || true
cat log
[ "$code" = 124 ] || { echo "it did not keep running ($code)" >&2; exit 1; }
if grep -i "service did not start\|could not start" log; then exit 1; fi
echo "== installed and runs"
