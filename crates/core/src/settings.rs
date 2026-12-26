//! Everything a person can set. Kept as JSON in ~/.config/kinescope/settings.json.

use crate::format::Format;
use serde::{Deserialize, Serialize};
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
}

impl Default for Replay {
    fn default() -> Self {
        Replay { on: false, seconds: 120, storage: Storage::Memory, clear_after_saving: true }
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
    pub replay: Replay,
    pub sleep: Sleep,
    pub overlay: Overlay,
    /// Shortcuts that work in every app. Off until asked for, as the desktop may show a question about it.
    pub shortcuts: bool,
    pub notifications: bool,
    /// Puts clips in a folder for the game that was running.
    pub game_folders: bool,
    /// Unset: Recordings and Replays in the Videos folder.
    pub recordings_folder: Option<PathBuf>,
    pub replays_folder: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        let track = |name: &str, source: &str| Track { name: name.into(), sources: vec![source.into()], on: true };
        Settings {
            source: Source::default(),
            format: Format::default(),
            quality: Quality::default(),
            fps: 60,
            constant_rate: false,
            cursor: true,
            tracks: vec![track("Desktop", "default_output"), track("Microphone", "default_input")],
            merge_tracks: false,
            replay: Replay::default(),
            sleep: Sleep::default(),
            overlay: Overlay::default(),
            shortcuts: false,
            notifications: true,
            game_folders: true,
            recordings_folder: None,
            replays_folder: None,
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

    /// Brings values the engine would refuse back into range.
    pub fn checked(mut self) -> Self {
        self.format = self.format.fitted();
        self.fps = self.fps.clamp(1, 500);
        self.replay.seconds = self.replay.seconds.clamp(2, 86400);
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
        self.recordings_folder.clone().unwrap_or_else(|| videos_dir().join("Recordings"))
    }

    pub fn replays(&self) -> PathBuf {
        self.replays_folder.clone().unwrap_or_else(|| videos_dir().join("Replays"))
    }
}

fn home() -> PathBuf {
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
fn videos_dir() -> PathBuf {
    let dirs = fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config").join("user-dirs.dirs")).unwrap_or_default();
    videos_from(&dirs, &home()).unwrap_or_else(|| home().join("Videos"))
}

fn videos_from(dirs: &str, home: &Path) -> Option<PathBuf> {
    let value = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_VIDEOS_DIR="))?.trim().trim_matches('"');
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
        assert_eq!(videos_from("XDG_VIDEOS_DIR=\"$HOME/Vídeos\"\n", home), Some("/home/a/Vídeos".into()));
        assert_eq!(videos_from("XDG_VIDEOS_DIR=\"/data/clips\"\n", home), Some("/data/clips".into()));
        assert_eq!(videos_from("XDG_VIDEOS_DIR=\"$HOME/\"\n", home), None);
        assert_eq!(videos_from("", home), None);
    }
}
