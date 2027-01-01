# SPDX-License-Identifier: GPL-3.0-or-later
# Fedora and openSUSE. Builds offline from the source tarball, a tarball of
# vendored crates and the engine's; packaging/rpm/make-sources.sh gets all
# three.

# Everything is stripped already (Cargo.toml and engine/compile.sh).
%global debug_package %{nil}

Name:           kinescope
Version:        0.3.0
Release:        1%{?dist}
Summary:        Record the screen and save replays
# Kinescope is GPL-3.0-or-later and GPU Screen Recorder GPL-3.0-only; the
# vendored Rust crates are MIT/Apache-2.0/BSD/ISC/Zlib/Unicode.
License:        GPL-3.0-or-later AND GPL-3.0-only AND Apache-2.0
URL:            https://github.com/nykouu/kinescope
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.xz
Source2:        gpu-screen-recorder.tar.gz

BuildRequires:  cargo >= 1.92
BuildRequires:  rust >= 1.92
BuildRequires:  gcc
BuildRequires:  meson
BuildRequires:  patch
BuildRequires:  pkgconfig(gtk4) >= 4.12
BuildRequires:  pkgconfig(libadwaita-1) >= 1.5
BuildRequires:  pkgconfig(gtk4-layer-shell-0)
BuildRequires:  pkgconfig(libavcodec)
BuildRequires:  pkgconfig(libavformat)
BuildRequires:  pkgconfig(libavutil)
BuildRequires:  pkgconfig(libavfilter)
BuildRequires:  pkgconfig(libswresample)
BuildRequires:  pkgconfig(x11)
BuildRequires:  pkgconfig(xcomposite)
BuildRequires:  pkgconfig(xrandr)
BuildRequires:  pkgconfig(xfixes)
BuildRequires:  pkgconfig(xdamage)
BuildRequires:  pkgconfig(libpulse)
BuildRequires:  pkgconfig(libpulse-simple)
BuildRequires:  pkgconfig(libva)
BuildRequires:  pkgconfig(libva-drm)
BuildRequires:  pkgconfig(libdrm)
BuildRequires:  pkgconfig(libcap)
BuildRequires:  pkgconfig(egl)
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(wayland-egl)
BuildRequires:  pkgconfig(wayland-scanner)
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  pkgconfig(libpipewire-0.3)
BuildRequires:  pkgconfig(vulkan)
BuildRequires:  desktop-file-utils

Requires:       hicolor-icon-theme
# For the gallery and the editor
Requires:       /usr/bin/ffmpeg
Requires:       /usr/bin/ffprobe
%if 0%{?suse_version}
Recommends:     gstreamer-plugins-good
Recommends:     gstreamer-plugins-bad
Recommends:     gstreamer-plugins-libav
Recommends:     pipewire-tools
%else
Requires:       libglvnd-egl
Recommends:     gstreamer1-plugins-good
Recommends:     gstreamer1-plugins-bad-free
Recommends:     gstreamer1-plugin-libav
Recommends:     pipewire-utils
%endif
Recommends:     xdg-desktop-portal

%description
Kinescope records the screen with little work for the graphics card, and keeps
the last moments ready to save. It remembers which screen to record, goes on
after the computer was asleep, and has a gallery and an editor for the clips.
It brings its own copy of GPU Screen Recorder.

%prep
%autosetup -n %{name}-%{version} -a 1
mkdir -p .cargo
cat > .cargo/config.toml <<'CFG'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
CFG

%build
export RUSTFLAGS="%{?build_rustflags}"
packaging/build.sh %{SOURCE2} --offline

%install
./install.sh --prefix %{_prefix} --destdir %{buildroot}

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.nykouu.Kinescope.desktop
%{buildroot}%{_bindir}/kinescope --version
%{buildroot}%{_bindir}/kinescope-cli --version

%files
%license LICENSE
%doc README.md
%{_bindir}/kinescope
%{_bindir}/kinescope-cli
%{_bindir}/kinescope-overlay
%{_bindir}/kinescope-service
%dir %{_prefix}/lib/kinescope
%{_prefix}/lib/kinescope/gpu-screen-recorder
# Records displays by name without asking for a password each time, as the
# package of GPU Screen Recorder does it
%caps(cap_sys_admin=ep) %{_prefix}/lib/kinescope/gsr-kms-server
%license %{_prefix}/lib/kinescope/gpu-screen-recorder.LICENSE
%license %{_prefix}/lib/kinescope/person-model.LICENSE
%{_datadir}/dbus-1/services/io.github.nykouu.Kinescope.Service.service
%{_datadir}/applications/io.github.nykouu.Kinescope.desktop
%{_datadir}/metainfo/io.github.nykouu.Kinescope.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/io.github.nykouu.Kinescope.*
%{_datadir}/icons/hicolor/symbolic/apps/kinescope-tray*.svg

%changelog
* Fri Jan 01 2027 nykouu <nykouu@users.noreply.github.com> - 0.3.0-1
- Export presets for Discord, clips open in the editor from their notification, undo for deleting, a smoother preview, and sounds

* Mon Dec 28 2026 nykouu <nykouu@users.noreply.github.com> - 0.2.0-1
- A webcam on top of the screen, with or without its background, zoom in the editor, and sound in the editor on PipeWire

* Sun Dec 27 2026 nykouu <nykouu@users.noreply.github.com> - 0.1.0-1
- First public release
