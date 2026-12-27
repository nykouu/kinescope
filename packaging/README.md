# Packaging Kinescope

Laid out like Blendhub's, Pictogram's, Transmogrify's and Illuminant's
`packaging/`, with the same scripts and workflow jobs.

| System | Package | Built and tested on |
|---|---|---|
| Arch Linux and derivatives | `.pkg.tar.zst` | Arch |
| Ubuntu 24.04 | `~ubuntu24.04_amd64.deb` | Ubuntu 24.04 |
| Ubuntu 26.04 | `~ubuntu26.04_amd64.deb` | Ubuntu 26.04 |
| Debian 13 | `~debian13_amd64.deb` | Debian 13 |
| Fedora 43, 44 and 45 | `.fc43.rpm`, `.fc44.rpm`, `.fc45.rpm` | that Fedora |
| openSUSE Tumbleweed | `.suse.rpm` | Tumbleweed |
| Anything with Flatpak | `.flatpak` (x86_64, aarch64) | GNOME 51 runtime, builds only |
| Anything else with glibc | AppImage | built on Arch, starts on Ubuntu 22.04 |

"Tested" means installed on a fresh system, every program asked for its
version, the message bus made to start the service, and the app opened under a
virtual display (`ci/install-test.sh`). There is no graphics card in a
container, so nothing here tests recording.

The recording engine is built against the system's FFmpeg, whose libraries
change with each release of a system. A package therefore only fits the release
it was built on. When a new Ubuntu, Debian or Fedora comes out, add it to the
`deb` or `rpm` job and to the `install` job in `packages.yml`.

Every native package installs `kinescope` (the app), `kinescope-cli`,
`kinescope-overlay` and `kinescope-service` in `/usr/bin`, the engine in
`/usr/lib/kinescope`, a file that lets the message bus start the service, the
desktop entry, AppStream metadata, the icons, the licences and the README. They
don't get in the way of an installed GPU Screen Recorder.

They also give the engine's helper, `gsr-kms-server`, the right
`cap_sys_admin`, as GPU Screen Recorder's own install does. With it, displays
and areas are recorded by name without asking for a password each time.

## Releasing

```sh
packaging/bump-version.sh 0.2.0 "One-line summary"
git commit -am "Release 0.2.0" && git push
```

Then publish a release with the new tag `v0.2.0` on GitHub's release page, or
push the tag. Either one runs `release.yml`: it checks that every file states
the same version, builds and tests every package, and adds them to the release
with `SHA256SUMS`. The release notes are `docs/releases/<version>.md` if it
exists, otherwise the one-line summary.

To try a change without releasing, push it to a branch or run **Packages**
from the Actions tab. The packages are then on the run's page.

## Building one by hand

Each `build.sh` takes `deps` (installs what the build needs, as root) or an
output folder:

```sh
packaging/arch/build.sh deps && packaging/arch/build.sh out    # Arch
packaging/deb/build.sh deps && packaging/deb/build.sh out      # Debian, Ubuntu
packaging/rpm/build.sh deps && packaging/rpm/build.sh out      # Fedora, openSUSE
packaging/ci/install-test.sh out                               # install and try it (root)
packaging/flatpak/build.sh                                     # build and install the Flatpak
packaging/flatpak/build.sh --bundle                            # or write a file to share
```

## Notes

- **Engine:** `engine/compile.sh` downloads GPU Screen Recorder's source, checks
  it, adds `engine/kinescope.patch` and builds it. The Flatpak does the same in
  a module. To move to another version, change it in `engine/compile.sh`,
  `engine/build.sh`, the PKGBUILD and the Flatpak manifest;
  `check-version.sh` tells when they differ.
- **`install.sh`** puts a built Kinescope in place for packages. It builds
  nothing. To install it just for yourself, use `scripts/install-local.sh`.
- **Flatpak and AppImage** can't start the helper for recording displays by
  name, so on Wayland they only offer the desktop's own choice of screen.
- **Flatpak:** it brings its own FFmpeg, as the runtime's makes no H.264 or
  H.265. It builds offline from `flatpak/cargo-sources.json`; after
  `Cargo.lock` changes, run `python3 packaging/flatpak/cargo-sources.py` (CI
  checks this). It asks the system which games and recorders run
  (`org.freedesktop.Flatpak`), which Flathub's reviewers may question.
- **AppImage:** quick-sharun from pkgforge-dev's Anylinux-AppImages (pinned
  revision) in an Arch container. It bundles every library, glibc and its
  loader included, so it runs on older systems too. The background service is
  the AppImage once more, because its files are only there while it runs.
