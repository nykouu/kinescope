# Kinescope

Record the screen and save replays. Built on
[GPU Screen Recorder](https://git.dec05eba.com/gpu-screen-recorder/about/), with
a GTK 4 and libadwaita interface.

Early version: recording, replay, streaming, screenshots, the overlay, shortcuts, the
gallery and trimming work.

## Install

[Releases](https://github.com/nykouu/kinescope/releases) have packages for Arch, Debian 13,
Ubuntu 24.04 and 26.04, Fedora 43 to 45 and openSUSE Tumbleweed, a Flatpak and an AppImage. All of
them bring the recording engine along. Take the package for exactly your release, because the
engine is built for the FFmpeg that comes with it.

- Fedora's and openSUSE's own FFmpeg leaves some formats out. If recording or saving in one fails,
  install the full one from [RPM Fusion](https://rpmfusion.org) or
  [Packman](https://en.opensuse.org/Additional_package_repositories#Packman).
- On Wayland, the Flatpak and the AppImage record what is chosen in the desktop's own dialog, but
  not a display by name or an area. That also means no HDR.
- The packages allow the engine's helper to read displays (`cap_sys_admin`), as GPU Screen Recorder's
  own install does, so recording a display by name needs no password.

## Build it yourself

Needs Rust, GTK 4.12, libadwaita 1.5, and the libraries that `engine/build.sh`
lists if they are missing. The gallery and the editor use the `ffmpeg` and `ffprobe`
programs. To play clips in the editor, GTK's GStreamer module and the GStreamer
plugins for the format are needed (`gst-plugins-good`, `gst-plugins-bad` and
`gst-libav` on Arch). Without them it shows single pictures, and cutting still works.
[packaging/](packaging/README.md) has the scripts for the packages.

```bash
engine/build.sh                # the recording engine, to ~/.local/lib/kinescope
scripts/install-local.sh       # the app, to ~/.local
scripts/install-local.sh --remove

kinescope-cli doctor           # is everything there?
kinescope-cli record           # start, and the same again to stop
kinescope-cli replay on
kinescope-cli save 30          # the last 30 seconds
kinescope-cli format editing   # AV1 and PCM in MP4
kinescope-cli help
```

The desktop asks once which screen to record. `kinescope-cli choose-screen` lets
it ask again. For shortcuts, bind these commands in the desktop's settings.

Settings are in `~/.config/kinescope/settings.json`. Under General they can be exported,
imported and reset. Ctrl+? shows the keys that work in the windows, and on the
Shortcuts page they can be changed.

### Recording a display by name, or an area

`kinescope-cli source DP-1` records a display without asking the desktop, and
so does an area drawn under Video in the settings. The
engine's helper has to be allowed to read displays, or it asks for the password
every time. Packages have done that already, and otherwise this does it:

```bash
sudo setcap cap_sys_admin+ep ~/.local/lib/kinescope/gsr-kms-server
```

HDR works only this way, with HEVC or AV1, as the desktop passes on ordinary colors.

## Camera

The Camera page of the settings puts a webcam on top of the screen. Drag it to its place in the
preview and choose its size. *Remove the Background* leaves only the person. A small neural
network does that on the processor, about 20 thousandths of a second for each picture, and nothing
leaves the computer.

It can be in recordings, streams and replays, each with its own switch, and the camera only runs
while one of them needs it or its preview is open. All of them share it. Its place, size and look
can be changed while recording, and `kinescope-cli camera` or the button in the overlay hides it
and brings it back. Screenshots and HDR videos are without it.

## Overlay and shortcuts

`kinescope-cli overlay` opens the overlay, and closes it again. It is either a panel
in the middle of the screen or a slim strip at the top. With
[gtk4-layer-shell](https://github.com/wmww/gtk4-layer-shell) installed while building,
it lies above full screen apps on desktops with the layer shell protocol (KDE Plasma,
Hyprland, Sway and others). Elsewhere, such as on GNOME, it is an ordinary window.

Shortcuts are set up through the desktop's portal. The suggestions are Alt+Z for the
overlay, Alt+F9 to record, Alt+F8 to pause, Alt+F10 to save the replay, Alt+F7 for a
screenshot and Alt+F6 to mute the microphone. They are off until switched on, on the Shortcuts
page of the settings, and the desktop decides about the keys. On desktops without that portal, bind these
commands in their own settings: `kinescope-cli overlay`, `record`, `pause`, `save`, `screenshot` and `mic`.

`kinescope-cli tray on` shows an icon in the tray, with a red dot while something is
recorded, streamed or kept for a replay. A click opens the window, a middle click the
overlay, and a right click a menu.

`kinescope-cli login on` starts the service at login, so replay is always there.

An audio track can hold everything that is heard, a microphone, one app, or everything except for
the apps that are ticked. *Choose Apps* in a track's menu changes them later.

Short sounds tell when a recording starts or stops and when a replay is saved. The start of a
recording is heard before it begins, about 0.3 seconds, so that it isn't in the file. The other
sounds are part of the desktop's sound like any other, so they are in a replay or stream that runs
at the time. *Sounds* in the settings switches them off.

## Gallery and trimming

Everything is saved to `Videos/Kinescope` and `Pictures/Kinescope`, unless other folders
are chosen under Folders in the settings. Clips from versions that used other folders can
be moved with one click in the gallery.

Files can have other names, made of `{kind}`, `{game}`, `{date}` and `{time}`.

New clips go into a folder for the game that was running, inside those folders.
Kinescope knows games started by Steam, Lutris and Heroic. For others, choose the game
in the clip's menu, or move the file to a folder with the game's name: the folders are
all there is, without a database. It can be switched off under Folders.

Deleted clips go to the trash, and Ctrl+Z brings them back.

A click on the notification about a saved replay or recording opens it in the editor.

The editor saves the result as a new clip and never changes the original. Its timeline
has a lane for the picture and one with a waveform for each audio track:

- Drag the ends to trim. Split a lane with S, and take the selected part out with Delete,
  or bring it back. A part of the picture is cut out of everything, a part of a track only
  becomes silent.
- Tracks, and single parts of them, can be louder or quieter. Tracks can also be left out,
  put in another order, renamed, or mixed into one.
- Crop to a shape such as 9:16, or freely.
- Ctrl and the mouse wheel zoom the timeline, and Ctrl+Z takes back every step.
- The mouse wheel, pinching or a double click zoom the preview, and dragging moves it. That
  is only for looking and changes nothing about the clip.

The preview leaves out what is cut and plays what will be heard. If a clip is too much for this
computer to play smoothly, the editor makes a lighter copy in the background and goes on with
that. The copy is only for looking and is removed when the editor closes.

*Fast* copies the picture as it is, so it can only start at a key frame, usually up to two
seconds earlier. *Exact* encodes it again, on an NVIDIA card if there is one, and so do
several parts and cropping.

What the new clip is made of is up to the preset. *Like the Clip* changes nothing. Those for
Discord, with and without Nitro, keep to its limits with AV1 and Opus, or H.265 where FFmpeg
has no encoder for AV1. A clip that fits already is not encoded again. Under *Options* the
size, video, audio, quality, resolution, frame rate and file type can be chosen one by one,
and *Save as Preset* keeps them for next time. The preset that was chosen last is there again
when the next clip is opened.

A click on the name at the top of the editor renames the clip.

## Streaming

Goes to Twitch, YouTube or a server of your own over RTMP, next to recording and replay.
The stream key is kept in `~/.config/kinescope/stream-keys.json`, which only you can
read. It is never shown again, and is not among the arguments of a running process. A
lost connection is tried again. After sleep, a stream stays off.

```bash
kinescope-cli stream key twitch   # asks for the key
kinescope-cli stream              # go live, and the same again to stop
```

## Games

Instant Replay can run only while a game does. Single games can have their own replay
length, quality and frame rate, or no replay at all. When a game ends, about half a
minute is left to save its last moments.

### Next to OBS and others

With *Suspend While Others Record*, on the Instant Replay page, replay stops while OBS
records or streams, and starts over when that ends. The same goes for other recorders.
*Also While Sharing the Screen* adds apps that share the screen, such as Discord or a
browser. It is off until switched on.
OBS counts only while it really records or streams, which Kinescope reads from its log.
For those, and for recorders that ask the desktop for the screen, `pw-dump` is needed, which comes with PipeWire.

## Sleep

The service holds sleep back for a moment, finishes the files, and starts again
after waking: replay from the beginning, a recording in a new file. It tries for
about a minute, as displays can take a while to come back.

With an NVIDIA card the driver has to keep video memory during sleep.
`kinescope-cli doctor` says whether it does.

## The engine

`engine/build.sh` builds GPU Screen Recorder with `engine/kinescope.patch`:

- PCM (16 and 24-bit), FLAC and AC-3 audio
- Mixing several sources into one track works with those formats
- Recording only audio no longer crashes
- Pictures from another program on top of the screen, for the camera

An installed GPU Screen Recorder is left alone, and is used if Kinescope's own
is missing, without the formats above.

Recording and replay each run an engine of their own. That way a recording can
be paused and can use other settings, for some more work for the graphics card
while both run.

## How it is put together

| | |
|---|---|
| `crates/core` | Formats, settings, and control of the engine |
| `crates/service` | Runs the engines, handles sleep, and offers all of it on D-Bus as `io.github.nykouu.Kinescope.Service` |
| `crates/cli` | `kinescope-cli` |
| `crates/app` | The window. Closing it stops nothing |
| `engine` | The patch for GPU Screen Recorder and its build script |
| `tests/service.py` | Tests the service with a stand-in engine and login manager |

## License

GPL-3.0-or-later. GPU Screen Recorder is GPL-3.0-only, by dec05eba.
What finds the person in the camera's picture is MediaPipe Selfie Segmentation by Google, under the
[Apache License 2.0](crates/service/model/LICENSE).
