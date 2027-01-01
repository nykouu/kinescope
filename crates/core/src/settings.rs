//! Everything a person can set. Kept as JSON in ~/.config/kinescope/settings.json.

use crate::camera::Camera;
use crate::engine::Role;
use crate::export::{self, Export};
use crate::format::Format;
use crate::stream::Stream;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

/// What to record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    /// The desktop asks once, and its answer is remembered.
    #[default]
    Ask,
    /// A display by name, such as DP-1. Never asks, but needs the engine's helper to have the right to read displays.
    Display {
        name: String,
    },
    Area {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Medium,
    #[default]
    High,
    VeryHigh,
    Ultra,
}

impl Quality {
    pub fn id(self) -> &'static str {
        match self {
            Quality::Medium => "medium",
            Quality::High => "high",
            Quality::VeryHigh => "very_high",
            Quality::Ultra => "ultra",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Storage {
    #[default]
    Memory,
    Disk,
}

/// One audio track. The sources are the engine's: default_output, default_input, device:…, app:… and app-inverse:….
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub sources: Vec<String>,
    #[serde(default = "yes")]
    pub on: bool,
    /// In percent
    #[serde(default = "full")]
    pub volume: u32,
}

impl Track {
    pub fn new(name: &str, source: &str) -> Self {
        Track { name: name.into(), sources: vec![source.into()], on: true, volume: 100 }
    }

    /// Whether it records what somebody says, rather than what is heard.
    pub fn is_microphone(&self) -> bool {
        let input = |s: &String| s == "default_input" || s.strip_prefix("device:").is_some_and(|d| d != "default_output" && !d.ends_with(".monitor"));
        !self.sources.is_empty() && self.sources.iter().all(input)
    }
}

fn full() -> u32 {
    100
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replay {
    pub on: bool,
    pub seconds: u32,
    pub storage: Storage,
    pub clear_after_saving: bool,
    /// Only runs while a game does
    pub only_in_games: bool,
    /// Doesn't run while OBS or something else records or streams
    pub yields: bool,
    /// Also while an app such as Discord or a browser shares the screen
    pub yields_to_sharing: bool,
}

impl Default for Replay {
    fn default() -> Self {
        Replay { on: false, seconds: 120, storage: Storage::Memory, clear_after_saving: true, only_in_games: false, yields: false, yields_to_sharing: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sleep {
    /// Start again after waking.
    pub resume: bool,
    pub save_replay_first: bool,
}

impl Default for Sleep {
    fn default() -> Self {
        Sleep { resume: true, save_replay_first: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Overlay {
    /// In the middle of the screen, with everything else dimmed
    #[default]
    Panel,
    /// A slim bar at the top
    Strip,
}

/// What is different for one game. Unset: as usual
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Game {
    pub name: String,
    pub replay: Option<bool>,
    pub seconds: Option<u32>,
    pub quality: Option<Quality>,
    pub fps: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Picture {
    #[default]
    Png,
    Jpg,
}

impl Picture {
    pub fn id(self) -> &'static str {
        if self == Picture::Png {
            "png"
        } else {
            "jpg"
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub source: Source,
    pub format: Format,
    pub quality: Quality,
    pub fps: u32,
    /// Some editors handle a changing frame rate badly.
    pub constant_rate: bool,
    pub cursor: bool,
    pub tracks: Vec<Track>,
    /// Put everything in one track instead of one track each.
    pub merge_tracks: bool,
    /// Records silence instead of all microphones
    pub mic_muted: bool,
    pub camera: Camera,
    pub replay: Replay,
    pub sleep: Sleep,
    pub stream: Stream,
    pub games: Vec<Game>,
    /// Presets for new clips that somebody made, besides those that are always there
    pub exports: Vec<Export>,
    /// The name of the one that was chosen last
    pub export: String,
    pub picture: Picture,
    pub overlay: Overlay,
    /// Shortcuts that work in every app. Off until asked for, as the desktop may show a question about it.
    pub shortcuts: bool,
    /// Other keys in the windows, by what they do. Several are separated by spaces, and none at all is possible too.
    pub keys: BTreeMap<String, String>,
    pub notifications: bool,
    /// Short sounds when a recording starts or stops, and when a replay is saved
    pub sounds: bool,
    /// An icon in the desktop's tray, with a red dot while something is captured
    pub tray: bool,
    /// Puts clips in a folder for the game that was running.
    pub game_folders: bool,
    /// How files are named, with {kind}, {game}, {date} and {time}. Unset: as usual
    pub names: Option<String>,
    /// Unset: in a folder named Kinescope inside Videos, and inside Pictures for screenshots
    pub recordings_folder: Option<PathBuf>,
    pub replays_folder: Option<PathBuf>,
    pub screenshots_folder: Option<PathBuf>,
    /// For clips from the trim editor
    pub trimmed_folder: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            source: Source::default(),
            format: Format::default(),
            quality: Quality::default(),
            fps: 60,
            constant_rate: false,
            cursor: true,
            tracks: vec![Track::new("Desktop", "default_output"), Track::new("Microphone", "default_input")],
            merge_tracks: false,
            mic_muted: false,
            camera: Camera::default(),
            replay: Replay::default(),
            sleep: Sleep::default(),
            stream: Stream::default(),
            games: Vec::new(),
            exports: Vec::new(),
            export: String::new(),
            picture: Picture::default(),
            overlay: Overlay::default(),
            shortcuts: false,
            keys: BTreeMap::new(),
            notifications: true,
            sounds: true,
            tray: false,
            game_folders: true,
            names: None,
            recordings_folder: None,
            replays_folder: None,
            screenshots_folder: None,
            trimmed_folder: None,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    /// The saved settings. A file that can't be read is kept under another name, so nothing is lost.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => return (Self::default(), Some(format!("Could not read {}: {e}", path.display()))),
        };
        match Self::parse(&text) {
            Ok(s) => (s, None),
            Err(e) => {
                let aside = path.with_extension("json.broken");
                let _ = fs::rename(path, &aside);
                (Self::default(), Some(format!("The settings were damaged ({e}). They are now in {}", aside.display())))
            }
        }
    }

    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str::<Settings>(text).map(Settings::checked)
    }

    /// Settings from a file that somebody exported, maybe on another computer. Folders that can't exist here are left out,
    /// and are the second part.
    pub fn import(text: &str) -> Result<(Self, Vec<PathBuf>), String> {
        // Every setting has a default, so any file with braces would do otherwise.
        let known = serde_json::from_str::<serde_json::Value>(text).is_ok_and(|v| v["format"].is_object() && v["source"].is_object());
        if !known {
            return Err("This is not a file with Kinescope’s settings".into());
        }
        let mut s = Self::parse(text).map_err(|e| format!("The file does not fit this version of Kinescope: {e}"))?;
        let mut missing = Vec::new();
        for f in [&mut s.recordings_folder, &mut s.replays_folder, &mut s.screenshots_folder, &mut s.trimmed_folder] {
            if let Some(p) = f.take_if(|p| !p.is_dir() && !p.parent().is_some_and(Path::is_dir)) {
                missing.push(p);
            }
        }
        Ok((s, missing))
    }

    /// Brings values the engine would refuse back into range.
    pub fn checked(mut self) -> Self {
        self.format = self.format.fitted();
        // What the desktop passes on has no HDR.
        self.format.hdr &= self.source != Source::Ask;
        self.camera = self.camera.checked();
        self.fps = self.fps.clamp(1, 500);
        self.replay.seconds = self.replay.seconds.clamp(2, 86400);
        self.names = self.names.filter(|n| !n.trim().is_empty() && n.trim() != crate::names::PATTERN);
        self.stream.fps = self.stream.fps.clamp(1, 120);
        self.stream.bitrate = self.stream.bitrate.clamp(500, 60000);
        self.tracks.iter_mut().for_each(|t| t.volume = t.volume.min(200));
        let mut seen: Vec<String> = export::presets().into_iter().map(|p| p.name).collect();
        self.exports = std::mem::take(&mut self.exports).into_iter().map(Export::checked).filter(|e| !e.name.is_empty()).collect();
        self.exports.retain(|e| {
            !seen.contains(&e.name) && {
                seen.push(e.name.clone());
                true
            }
        });
        for g in &mut self.games {
            g.seconds = g.seconds.map(|s| s.clamp(2, 86400));
            g.fps = g.fps.map(|f| f.clamp(1, 500));
        }
        self
    }

    /// Written to a new file first, so a crash can't leave half of it.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let new = path.with_extension("json.new");
        fs::write(&new, self.to_json())?;
        fs::rename(new, path)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("settings are always valid JSON") + "\n"
    }

    pub fn recordings(&self) -> PathBuf {
        self.recordings_folder.clone().unwrap_or_else(|| videos_dir().join("Kinescope/Recordings"))
    }

    pub fn replays(&self) -> PathBuf {
        self.replays_folder.clone().unwrap_or_else(|| videos_dir().join("Kinescope/Replays"))
    }

    pub fn screenshots(&self) -> PathBuf {
        self.screenshots_folder.clone().unwrap_or_else(|| pictures_dir().join("Kinescope"))
    }

    pub fn trimmed(&self) -> PathBuf {
        self.trimmed_folder.clone().unwrap_or_else(|| videos_dir().join("Kinescope/Trimmed"))
    }

    /// Whether the camera has a place in what this makes, even if it is hidden for the moment.
    pub fn has_camera(&self, role: Role) -> bool {
        let c = &self.camera;
        // Its colors would be wrong in HDR.
        c.on && match role {
            Role::Recording => c.in_recordings && !self.format.hdr,
            Role::Replay => c.in_replays && !self.format.hdr,
            Role::Stream => c.in_streams,
            Role::Screenshot => false,
        }
    }

    fn game(&self, name: Option<&str>) -> Option<&Game> {
        // As folders, because a name that was picked from the gallery lacks some characters.
        let folder = crate::games::folder(name?)?;
        self.games.iter().find(|g| crate::games::folder(&g.name).as_ref() == Some(&folder))
    }

    /// With what is different for the game that is running.
    pub fn for_game(mut self, name: Option<&str>) -> Self {
        if let Some(g) = self.game(name).cloned() {
            self.replay.seconds = g.seconds.unwrap_or(self.replay.seconds);
            self.quality = g.quality.unwrap_or(self.quality);
            self.fps = g.fps.unwrap_or(self.fps);
        }
        self
    }

    /// Why Instant Replay shouldn't run right now, even though it is switched on.
    pub fn replay_waits(&self, game: Option<&str>) -> Option<String> {
        match (self.game(game).and_then(|g| g.replay), game) {
            (Some(false), Some(name)) => Some(format!("Switched off for {name}")),
            (Some(true), _) => None,
            (_, None) if self.replay.only_in_games => Some("Starts with the next game".into()),
            _ => None,
        }
    }

    /// Whether a clip's place or name depends on its game.
    pub fn files_by_game(&self) -> bool {
        self.game_folders || self.names.as_ref().is_some_and(|n| n.contains("{game}"))
    }

    /// Whether anything depends on which game is running.
    pub fn watches_games(&self) -> bool {
        self.replay.only_in_games || !self.games.is_empty()
    }
}

pub(crate) fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

fn xdg(name: &str, fallback: &str) -> PathBuf {
    env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback))
}

pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("kinescope/gallery")
}

pub fn config_dir() -> PathBuf {
    config_home().join("kinescope")
}

/// Things to remember that aren't settings, such as which screen was chosen.
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("kinescope")
}

pub fn runtime_dir() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(state_dir).join("kinescope")
}

/// The Videos folder, which has another name in other languages.
pub fn videos_dir() -> PathBuf {
    user_dir("VIDEOS", "Videos")
}

pub fn pictures_dir() -> PathBuf {
    user_dir("PICTURES", "Pictures")
}

fn user_dir(kind: &str, fallback: &str) -> PathBuf {
    let dirs = fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config").join("user-dirs.dirs")).unwrap_or_default();
    dir_from(&dirs, kind, &home()).unwrap_or_else(|| home().join(fallback))
}

fn dir_from(dirs: &str, kind: &str, home: &Path) -> Option<PathBuf> {
    let value = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_")?.strip_prefix(kind)?.strip_prefix("_DIR="))?.trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // Pointing at the home folder itself is how the folder is switched off.
    (path.is_absolute() && path != home && path != home.join("")).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_change_some_things() {
        let hades = Game { name: "Hades II".into(), seconds: Some(30), fps: Some(120), ..Default::default() };
        let off = Game { name: "Chess".into(), replay: Some(false), ..Default::default() };
        let mut s = Settings { games: vec![hades, off], ..Default::default() };
        let with = |s: &Settings, g| s.clone().for_game(g);
        assert_eq!((with(&s, Some("Hades II")).replay.seconds, with(&s, Some("Hades II")).fps), (30, 120));
        assert_eq!(with(&s, Some("Celeste")), s);
        assert_eq!(s.replay_waits(None), None);
        assert_eq!(s.replay_waits(Some("Chess")).unwrap(), "Switched off for Chess");
        s.replay.only_in_games = true;
        assert!(s.replay_waits(None).is_some() && s.replay_waits(Some("Celeste")).is_none());
    }

    #[test]
    fn microphones() {
        let mic = |s: &str| Track::new("", s).is_microphone();
        assert!(mic("default_input") && mic("device:alsa_input.usb"));
        assert!(!mic("default_output") && !mic("device:alsa_output.pci.monitor") && !mic("app:Discord") && !mic("device:default_output"));
    }
    use crate::format::{Audio, Container};

    #[test]
    fn missing_settings_get_defaults_and_bad_ones_are_corrected() {
        let s = Settings::parse(r#"{"fps": 0, "format": {"container": "mov", "video": "av1", "audio": "opus"}, "replay": {"seconds": 1}}"#).unwrap();
        assert_eq!((s.fps, s.replay.seconds, s.tracks.len()), (1, 2, 2));
        assert_eq!((s.format.container, s.format.audio), (Container::Mov, Audio::Pcm24));
        assert_eq!(Settings::parse(&s.to_json()).unwrap(), s);
        assert_eq!(Settings::parse("{}").unwrap(), Settings::default());
    }

    #[test]
    fn importing() {
        let mut s = Settings { fps: 144, replays_folder: Some("/not/here/at all".into()), recordings_folder: Some("/clips".into()), ..Default::default() };
        let (new, missing) = Settings::import(&s.to_json()).unwrap();
        assert_eq!(missing, [PathBuf::from("/not/here/at all")]);
        s.replays_folder = None;
        assert_eq!(new, s);
        for bad in ["", "{}", "[1]", r#"{"format": 3, "source": {}}"#, r#"{"format": {"video": "h999"}, "source": {"kind": "ask"}}"#] {
            assert!(Settings::import(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hdr_needs_a_display_by_name() {
        let mut s = Settings { source: Source::Display { name: "DP-1".into() }, ..Default::default() };
        s.format.video = crate::format::Video::Hevc;
        s.format.hdr = true;
        assert!(s.clone().checked().format.hdr);
        s.source = Source::Ask;
        assert!(!s.checked().format.hdr);
    }

    #[test]
    fn damaged_settings_are_set_aside() {
        let dir = env::temp_dir().join(format!("kinescope-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "{ not json").unwrap();
        let (s, problem) = Settings::load(&path);
        assert!(s == Settings::default() && problem.is_some());
        assert_eq!(fs::read_to_string(dir.join("settings.json.broken")).unwrap(), "{ not json");
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), (s, None));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn videos_folder_follows_the_desktop() {
        let home = Path::new("/home/a");
        assert_eq!(dir_from("XDG_VIDEOS_DIR=\"$HOME/Vídeos\"\n", "VIDEOS", home), Some("/home/a/Vídeos".into()));
        assert_eq!(dir_from("XDG_VIDEOS_DIR=\"/data/clips\"\n", "VIDEOS", home), Some("/data/clips".into()));
        assert_eq!(dir_from("XDG_VIDEOS_DIR=\"$HOME/\"\n", "VIDEOS", home), None);
        assert_eq!(dir_from("", "VIDEOS", home), None);
    }
}
