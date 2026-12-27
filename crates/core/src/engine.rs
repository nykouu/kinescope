//! The recording engine, GPU Screen Recorder: where it is, what it can do and how to start it.

use crate::camera;
use crate::format::{Format, Video};
use crate::settings::{state_dir, Settings, Source, Storage, Track};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

pub const PROGRAM: &str = "gpu-screen-recorder";
/// Exit code when somebody closes the desktop's question about what to share.
pub const CANCELLED: i32 = 60;
/// Exit codes when the graphics card can't encode a picture of this size, or this format at all.
pub const TOO_LARGE: i32 = 53;
pub const NO_SUCH_FORMAT: i32 = 54;

/// What to do differently when the picture is too large for the chosen format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adjust {
    Video(Video),
    Shrink { width: u32, height: u32 },
}

impl Adjust {
    /// In the order to try them. H.264 often ends at 4096 pixels, which two displays side by side exceed. The others go
    /// further, and a sharp picture matters more than the format. Whoever chose one of those needs it, so it stays.
    pub fn options(format: &Format, limit: (u32, u32)) -> Vec<Adjust> {
        let mut all = Vec::new();
        if format.video == Video::H264 {
            all.extend([Video::Hevc, Video::Av1].into_iter().filter(|v| format.container.video().contains(v)).map(Adjust::Video));
        }
        all.push(Adjust::Shrink { width: limit.0, height: limit.1 });
        all
    }

    /// Explains it to the person who recorded.
    pub fn note(self, format: &Format) -> String {
        let chosen = format.video.label();
        match self {
            Adjust::Video(v) => format!("The picture is too large for {chosen}, so it is recorded as {}", v.label()),
            Adjust::Shrink { width, .. } => format!("The picture is too large for {chosen}, so it is made smaller, to {width} pixels at most"),
        }
    }
}

/// The largest size from the engine's message: "The max resolution for video codec h264 is 4096x4096 while …"
pub fn size_limit(message: &str) -> Option<(u32, u32)> {
    let (w, h) = message.split_once("max resolution")?.1.split_once(" is ")?.1.split_whitespace().next()?.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?)).filter(|(w, h)| *w > 0 && *h > 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Recording,
    Replay,
    Stream,
    Screenshot,
}

impl Role {
    pub fn id(self) -> &'static str {
        match self {
            Role::Recording => "recording",
            Role::Replay => "replay",
            Role::Stream => "stream",
            Role::Screenshot => "screenshot",
        }
    }

    /// Where the desktop's permission for a screen is kept. One each: a permission works once and is then replaced, so
    /// two engines can't share it.
    pub fn token(self) -> PathBuf {
        state_dir().join(format!("screen-{}", self.id()))
    }
}

/// Kinescope's own engine if there is one, otherwise the system's.
pub fn find() -> Option<PathBuf> {
    if let Some(p) = env::var_os("KINESCOPE_ENGINE") {
        return Some(p.into());
    }
    let mut places = Vec::new();
    if let Some(prefix) = env::current_exe().ok().as_deref().and_then(Path::parent).and_then(Path::parent) {
        places.push(prefix.join("lib/kinescope"));
    }
    if let Some(home) = env::var_os("HOME") {
        places.push(Path::new(&home).join(".local/lib/kinescope"));
    }
    places.push("/usr/lib/kinescope".into());
    places.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    places.into_iter().map(|p| p.join(PROGRAM)).find(|p| p.is_file())
}

/// Whether this engine has the audio formats Kinescope adds.
pub fn has_our_formats(engine: &Path) -> bool {
    ask(engine, "--help").is_some_and(|t| t.contains("pcm_s24"))
}

/// Whether this engine has what Kinescope adds for streams and volume.
pub fn has_our_controls(engine: &Path) -> bool {
    ask(engine, "--help").is_some_and(|t| t.contains("volume:<percent>") && t.contains("env:GSR_OUTPUT"))
}

/// Output of one of the engine's information commands. The help comes with an error code and partly on stderr.
pub fn ask(engine: &Path, what: &str) -> Option<String> {
    let out = Command::new(engine).arg(what).stdin(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
}

/// The displays by name, with their size.
pub fn displays(engine: &Path) -> Vec<(String, String)> {
    let Ok(out) = Command::new(engine).arg("--list-monitors").stdin(Stdio::null()).stderr(Stdio::null()).output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.split_once('|')).map(|(n, s)| (n.to_owned(), s.to_owned())).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    Device {
        id: String,
        name: String,
    },
    /// An app that is making sound right now
    App(String),
}

/// What can be heard: devices and apps.
pub fn sounds(engine: &Path) -> Vec<Sound> {
    let list = |what: &str| {
        let out = Command::new(engine).arg(what).stdin(Stdio::null()).stderr(Stdio::null()).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    let (devices, apps) = (list("--list-audio-devices"), list("--list-application-audio"));
    let devices = devices.lines().filter_map(|l| l.split_once('|')).map(|(id, name)| Sound::Device { id: id.into(), name: name.into() });
    devices.chain(apps.lines().filter(|l| !l.is_empty()).map(|l| Sound::App(l.into()))).collect()
}

/// The engine's arguments. `output` is a file for a recording and a folder for replays.
pub fn arguments(s: &Settings, role: Role, adjust: Option<Adjust>, output: &Path, socket: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut opt = |name: &str, value: OsString| a.extend([name.into(), value]);
    let screen = |name: &str| -> OsString {
        let mut w = OsString::from(name);
        if s.has_camera(role) {
            // On top of the screen
            w.push("|frames:");
            w.push(camera::frames_path());
        }
        w
    };
    match &s.source {
        Source::Ask => {
            opt("-w", screen("portal"));
            opt("-restore-portal-session", "yes".into());
            opt("-portal-session-token-filepath", role.token().into());
        }
        Source::Display { name } => opt("-w", screen(name)),
        Source::Area { x, y, width, height } => {
            opt("-w", screen("region"));
            opt("-region", format!("{width}x{height}+{x}+{y}").into());
        }
    }
    if role == Role::Screenshot {
        opt("-cursor", if s.cursor { "yes" } else { "no" }.into());
        opt("-q", s.quality.id().into());
        opt("-v", "no".into());
        opt("-o", output.into());
        return a;
    }
    if role == Role::Stream {
        let t = &s.stream;
        match t.height {
            0 => {}
            h => opt("-s", format!("{}x{h}", h * 16 / 9).into()),
        }
        if let (0, Some(Adjust::Shrink { width, height })) = (t.height, adjust) {
            opt("-s", format!("{width}x{height}").into());
        }
        for (name, value) in [("-c", "flv"), ("-k", "h264"), ("-ac", "aac"), ("-ab", "160"), ("-bm", "cbr"), ("-fm", "cfr"), ("-keyint", "2")] {
            opt(name, value.into());
        }
        opt("-q", t.bitrate.to_string().into());
        opt("-f", t.fps.to_string().into());
        opt("-cursor", if s.cursor { "yes" } else { "no" }.into());
        // There is only room for one track.
        let on: Vec<&Track> = recorded(s).collect();
        if !on.is_empty() {
            opt("-a", audio("", on.iter().flat_map(|t| t.sources.iter().map(|x| (x, volume(s, t))))).into());
        }
        opt("-v", "no".into());
        opt("-ipc", socket.into());
        // The real address is in the environment, as everybody can read the arguments.
        opt("-o", "env:GSR_OUTPUT".into());
        return a;
    }
    let mut f = s.format;
    match adjust {
        Some(Adjust::Video(v)) => f.video = v,
        Some(Adjust::Shrink { width, height }) => opt("-s", format!("{width}x{height}").into()),
        None => {}
    }
    let video = match f {
        Format { hdr: true, .. } => format!("{}_hdr", f.video.id()),
        Format { ten_bit: true, .. } => format!("{}_10bit", f.video.id()),
        _ => f.video.id().into(),
    };
    opt("-c", f.container.id().into());
    opt("-k", video.into());
    opt("-ac", f.audio.id().into());
    opt("-q", s.quality.id().into());
    opt("-f", s.fps.to_string().into());
    opt("-fm", if s.constant_rate { "cfr" } else { "vfr" }.into());
    opt("-cursor", if s.cursor { "yes" } else { "no" }.into());
    let on: Vec<&Track> = recorded(s).collect();
    let sources = |t: &'_ Track| t.sources.iter().map(|x| (x.clone(), volume(s, t))).collect::<Vec<_>>();
    if s.merge_tracks && !on.is_empty() {
        let names: Vec<&str> = on.iter().map(|t| t.name.as_str()).filter(|n| !n.is_empty()).collect();
        opt("-a", audio(&names.join(" + "), on.iter().flat_map(|t| sources(t))).into());
    } else {
        on.into_iter().for_each(|t| opt("-a", audio(&t.name, sources(t)).into()));
    }
    if role == Role::Replay {
        opt("-r", s.replay.seconds.to_string().into());
        opt("-replay-storage", if s.replay.storage == Storage::Disk { "disk" } else { "ram" }.into());
        opt("-restart-replay-on-save", if s.replay.clear_after_saving { "yes" } else { "no" }.into());
    }
    opt("-v", "no".into());
    opt("-ipc", socket.into());
    opt("-o", output.into());
    a
}

/// The tracks that are switched on, in order.
fn recorded(s: &Settings) -> impl Iterator<Item = &Track> {
    s.tracks.iter().filter(|t| t.on && !t.sources.is_empty())
}

fn volume(s: &Settings, t: &Track) -> u32 {
    if s.mic_muted && t.is_microphone() {
        0
    } else {
        t.volume
    }
}

/// The volume of every source, in the order of the arguments: what a running engine takes to change them.
pub fn volumes(s: &Settings) -> String {
    recorded(s).flat_map(|t| t.sources.iter().map(|_| volume(s, t).to_string())).collect::<Vec<_>>().join(",")
}

/// The same with everything at full volume. If only that differs, a running engine doesn't have to start again.
pub fn at_full_volume(mut s: Settings) -> Settings {
    s.mic_muted = false;
    s.tracks.iter_mut().for_each(|t| t.volume = 100);
    s
}

/// One audio track for the engine. The name is written to the file, where players and editors can show it.
fn audio(name: &str, sources: impl IntoIterator<Item = (impl AsRef<str>, u32)>) -> String {
    let mut parts = Vec::new();
    if !name.is_empty() {
        // The engine takes | as the end of a name.
        parts.push(format!("name:{}", name.replace('|', "/")));
    }
    let mut last = 100;
    for (source, volume) in sources {
        if volume != last {
            parts.push(format!("volume:{volume}"));
            last = volume;
        }
        parts.push(source.as_ref().into());
    }
    parts.join("|")
}

/// Forgets which screen was chosen, so the desktop asks again.
pub fn forget_screen() {
    for role in [Role::Recording, Role::Replay, Role::Stream, Role::Screenshot] {
        let _ = fs::remove_file(role.token());
    }
}

/// How NVIDIA's driver treats video memory during sleep. If it doesn't keep all of it, recording stays broken after waking
/// until the driver is loaded again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Nvidia {
    Keeps,
    /// Drops it. The setting is the one that changes this for the driver in use.
    Drops {
        driver: String,
        setting: &'static str,
        /// Whether the driver's systemd services have to be on as well.
        services: bool,
    },
}

/// None: no NVIDIA card.
pub fn nvidia_sleep() -> Option<Nvidia> {
    let read = |name: &str| fs::read_to_string(Path::new("/proc/driver/nvidia").join(name)).ok();
    Some(nvidia(&read("params")?, &read("version").unwrap_or_default()))
}

fn nvidia(params: &str, version: &str) -> Nvidia {
    let value = |name: &str| params.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')).map(str::trim);
    let line = version.lines().next().unwrap_or_default();
    let driver = line.split_whitespace().find(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit())).unwrap_or_default();
    let major: u32 = driver.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(0);
    // Since 595 the open modules can do this by themselves, and since 615 they do unless told not to.
    let open = line.contains("Open Kernel Module");
    let notifiers = value("UseKernelSuspendNotifiers");
    let by_itself = open && (notifiers == Some("1") || (major >= 615 && notifiers != Some("0")));
    if by_itself || value("PreserveVideoMemoryAllocations") == Some("1") {
        return Nvidia::Keeps;
    }
    let new = open && major >= 595;
    let setting = if new { "NVreg_UseKernelSuspendNotifiers=1" } else { "NVreg_PreserveVideoMemoryAllocations=1 NVreg_TemporaryFilePath=/var/tmp" };
    Nvidia::Drops { driver: driver.into(), setting, services: !new }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Preset;

    fn args(s: &Settings, role: Role) -> String {
        let a = arguments(s, role, None, Path::new("/v/out"), Path::new("/run/s"));
        a.iter().map(|x| x.to_string_lossy()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_chosen_screen_is_always_restored() {
        let mut s = Settings::default();
        let (rec, rep) = (args(&s, Role::Recording), args(&s, Role::Replay));
        for a in [&rec, &rep] {
            assert!(a.starts_with("-w portal -restore-portal-session yes -portal-session-token-filepath /"));
        }
        assert!(rec.contains("screen-recording") && rep.contains("screen-replay"));
        s.source = Source::Display { name: "DP-1".into() };
        assert!(args(&s, Role::Recording).starts_with("-w DP-1 -c"));
        s.source = Source::Area { x: 10, y: 20, width: 800, height: 600 };
        assert!(args(&s, Role::Recording).starts_with("-w region -region 800x600+10+20"));
    }

    #[test]
    fn formats_and_tracks() {
        let mut s = Settings { format: Preset::Editing.format(), ..Default::default() };
        assert!(args(&s, Role::Recording).contains("-c mp4 -k av1 -ac pcm_s24"));
        s.format.ten_bit = true;
        let a = args(&s, Role::Replay);
        assert!(a.contains("-k av1_10bit") && a.contains("-a name:Desktop|default_output -a name:Microphone|default_input -r 120 -replay-storage ram"));
        s.format.hdr = true;
        assert!(args(&s, Role::Recording).contains("-k av1_hdr"));
        s.merge_tracks = true;
        assert!(args(&s, Role::Recording).contains("-a name:Desktop + Microphone|default_output|default_input -v"));
        s.merge_tracks = false;
        s.tracks.swap(0, 1);
        s.tracks[0].name = "Me | live".into();
        assert!(args(&s, Role::Recording).contains("-a name:Me / live|default_input -a name:Desktop|default_output"), "in the chosen order");
        s.tracks[0].on = false;
        s.tracks[1].name.clear();
        assert!(args(&s, Role::Recording).contains("-a default_output -v"));
        assert!(!args(&s, Role::Recording).contains("-r "));
    }

    #[test]
    fn volumes_and_streams() {
        let mut s = Settings::default();
        s.tracks[0].volume = 50;
        assert!(args(&s, Role::Recording).contains("-a name:Desktop|volume:50|default_output -a name:Microphone|default_input"));
        s.mic_muted = true;
        assert_eq!(volumes(&s), "50,0");
        s.merge_tracks = true;
        s.tracks.swap(0, 1);
        assert!(args(&s, Role::Recording).contains("|volume:0|default_input|volume:50|default_output"));
        assert_eq!(volumes(&s), "0,50");
        assert_eq!(volumes(&at_full_volume(s.clone())), "100,100");
        let a = args(&s, Role::Stream);
        assert!(
            a.contains("-s 1920x1080 -c flv -k h264") && a.contains("-a volume:0|default_input|volume:50|default_output") && a.ends_with("-o env:GSR_OUTPUT")
        );
        assert!(args(&s, Role::Screenshot).contains("screen-screenshot -cursor yes"));
    }

    #[test]
    fn camera_on_top() {
        let mut s = Settings { source: Source::Display { name: "DP-1".into() }, ..Default::default() };
        assert!(!args(&s, Role::Stream).contains("frames"));
        s.camera.on = true;
        for role in [Role::Recording, Role::Stream] {
            assert!(args(&s, role).starts_with("-w DP-1|frames:/") && args(&s, role).contains("/camera.frames -"));
        }
        assert!(args(&s, Role::Replay).starts_with("-w DP-1 ") && args(&s, Role::Screenshot).starts_with("-w DP-1 "));
        let before = args(&s, Role::Recording);
        (s.camera.hidden, s.camera.x, s.camera.size, s.camera.cut_out) = (true, 3, 50, true);
        assert_eq!(args(&s, Role::Recording), before, "these change while it is running");
        s.format.hdr = true;
        assert!(args(&s, Role::Recording).starts_with("-w DP-1 ") && args(&s, Role::Stream).contains("frames"));
    }

    #[test]
    fn too_large_for_the_format() {
        let e = "The max resolution for video codec h264 is 4096x4096 while you are trying to capture at resolution 4530x1440. Change capture resolution or video codec and try again";
        assert_eq!(size_limit(e), Some((4096, 4096)));
        assert_eq!(size_limit("failed to load opengl"), None);
        let shrink = Adjust::Shrink { width: 4096, height: 4096 };
        let options = |p: Preset| Adjust::options(&p.format(), (4096, 4096));
        assert_eq!(options(Preset::Everyday), [Adjust::Video(Video::Hevc), Adjust::Video(Video::Av1), shrink]);
        assert_eq!(options(Preset::Editing), [shrink]);
        let s = Settings::default();
        let with =
            |a| arguments(&s, Role::Recording, Some(a), Path::new("/o"), Path::new("/s")).iter().map(|x| x.to_string_lossy()).collect::<Vec<_>>().join(" ");
        assert!(with(Adjust::Video(Video::Hevc)).contains("-k hevc ") && with(shrink).contains("-s 4096x4096 -c mp4 -k h264 "));
    }

    #[test]
    fn nvidia_drivers() {
        let open = |v: &str| format!("NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  {v}  Release Build\nGCC version: 16.1.1\n");
        let closed = "NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.159.04  Mon Dec 1\n";
        let (off, on) = ("PreserveVideoMemoryAllocations: 0\n", "PreserveVideoMemoryAllocations: 1\n");
        let n = |v: &str| format!("{off}UseKernelSuspendNotifiers: {v}\n");
        assert_eq!(nvidia(on, closed), Nvidia::Keeps);
        assert_eq!(nvidia(&n("1"), &open("595.84")), Nvidia::Keeps);
        assert_eq!(nvidia(off, &open("615.78.08")), Nvidia::Keeps);
        let drops = |r| match r {
            Nvidia::Drops { driver, setting, services } => (driver, setting.contains("Notifiers"), services),
            Nvidia::Keeps => panic!("it drops it"),
        };
        assert_eq!(drops(nvidia(off, closed)), ("580.159.04".into(), false, true));
        assert_eq!(drops(nvidia(&n("0"), &open("595.84"))), ("595.84".into(), true, false));
        assert_eq!(drops(nvidia(&n("0"), &open("615.78.08"))), ("615.78.08".into(), true, false));
        // The setting does nothing for the closed modules.
        assert_eq!(drops(nvidia(&n("1"), closed)), ("580.159.04".into(), false, true));
    }
}
