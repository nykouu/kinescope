//! Where to stream to, and the keys for it. The keys are kept apart from the settings, in a file only the user can read.

use crate::settings::config_dir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::{fs, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    #[default]
    Twitch,
    YouTube,
    Custom,
}

impl Site {
    pub const ALL: [Site; 3] = [Site::Twitch, Site::YouTube, Site::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Site::Twitch => "Twitch",
            Site::YouTube => "YouTube",
            Site::Custom => "Custom",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Site::Twitch => "twitch",
            Site::YouTube => "youtube",
            Site::Custom => "custom",
        }
    }

    pub fn from_id(id: &str) -> Option<Site> {
        Site::ALL.into_iter().find(|s| s.id() == id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stream {
    pub site: Site,
    /// Only for Custom
    pub server: String,
    /// The picture is made smaller to fit. 0: as it is
    pub height: u32,
    pub fps: u32,
    /// In kilobits per second
    pub bitrate: u32,
}

impl Default for Stream {
    fn default() -> Self {
        Stream { site: Site::Twitch, server: String::new(), height: 1080, fps: 60, bitrate: 6000 }
    }
}

impl Stream {
    fn server(&self) -> Result<String, String> {
        let server = match self.site {
            // Both encrypted. Twitch finds the nearest of its servers by itself.
            Site::Twitch => "rtmps://ingest.global-contribute.live-video.net:443/app",
            Site::YouTube => "rtmps://a.rtmps.youtube.com:443/live2",
            Site::Custom => self.server.trim().trim_end_matches('/'),
        };
        if ["rtmp://", "rtmps://"].iter().any(|p| server.strip_prefix(p).is_some_and(|rest| !rest.is_empty())) {
            Ok(server.into())
        } else if server.is_empty() {
            Err("Enter the address of the server first".into())
        } else {
            Err("The address of the server has to start with rtmp:// or rtmps://".into())
        }
    }

    /// The whole address, with the key.
    pub fn address(&self) -> Result<String, String> {
        let server = self.server()?;
        match key(self.site) {
            Some(key) => Ok(format!("{server}/{key}")),
            // Some servers of one's own don't need any.
            None if self.site == Site::Custom => Ok(server),
            None => Err(format!("Enter the stream key from {} first", self.site.label())),
        }
    }

    /// What suits this size, in kilobits per second.
    pub fn suggested(height: u32, fps: u32, site: Site) -> u32 {
        let base = match height {
            0 | 1441.. => 24000,
            1081..=1440 => 15000,
            721..=1080 => 6000,
            _ => 4500,
        };
        let rate = if fps <= 30 { base * 3 / 4 } else { base };
        // Twitch takes no more.
        if site == Site::Twitch {
            rate.min(6000)
        } else {
            rate
        }
    }
}

fn file() -> PathBuf {
    config_dir().join("stream-keys.json")
}

fn keys() -> BTreeMap<Site, String> {
    fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn key(site: Site) -> Option<String> {
    keys().remove(&site).filter(|k| !k.is_empty())
}

/// An empty key removes it.
pub fn set_key(site: Site, key: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut keys = keys();
    // People often copy a space or a line break with it.
    let key: String = key.split_whitespace().collect();
    if key.is_empty() {
        keys.remove(&site);
    } else {
        keys.insert(site, key);
    }
    let file = file();
    fs::create_dir_all(config_dir())?;
    let new = file.with_extension("new");
    let _ = fs::remove_file(&new);
    let text = serde_json::to_string_pretty(&keys).expect("always valid JSON");
    // Nobody else can read it at any moment.
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?.write_all(text.as_bytes())?;
    fs::rename(new, file)
}

/// Takes the key out of a message.
pub fn without_key(text: &str, site: Site) -> String {
    match key(site) {
        Some(key) => text.replace(&key, "•••"),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let custom = |server: &str| Stream { site: Site::Custom, server: server.into(), ..Default::default() }.server();
        assert_eq!(custom(" rtmp://localhost/live/ ").unwrap(), "rtmp://localhost/live");
        assert!(custom("").unwrap_err().contains("first") && custom("file:///etc/x").is_err() && custom("rtmp://").is_err());
        assert!(Stream::default().server().unwrap().starts_with("rtmps://"));
    }

    #[test]
    fn suggestions() {
        assert_eq!(Stream::suggested(1080, 60, Site::Twitch), 6000);
        assert_eq!(Stream::suggested(1440, 60, Site::Twitch), 6000);
        assert_eq!(Stream::suggested(1440, 60, Site::YouTube), 15000);
        assert_eq!(Stream::suggested(720, 30, Site::Custom), 3375);
    }
}
