//! What a new clip becomes: how large, in which formats, and presets for that.

use crate::clips::{Info, Sound};
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Video {
    #[default]
    Same,
    /// The most picture for its size: AV1, or else H.265
    Best,
    Av1,
    Hevc,
    H264,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Audio {
    #[default]
    Same,
    Opus,
    Aac,
    Mp3,
    Ac3,
    Flac,
    Pcm,
}

/// Only matters when the size has no limit, which decides about it otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    #[default]
    High,
    Balanced,
    Small,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum File {
    /// Like the clip, if that can hold it. Otherwise MP4
    #[default]
    Same,
    Mp4,
    Mkv,
    Mov,
}

pub const VIDEOS: [(Video, &str); 5] =
    [(Video::Same, "Same as Clip"), (Video::Best, "AV1, or H.265"), (Video::Av1, "AV1"), (Video::Hevc, "H.265"), (Video::H264, "H.264")];
pub const AUDIOS: [(Audio, &str); 7] = [
    (Audio::Same, "Same as Clip"),
    (Audio::Opus, "Opus"),
    (Audio::Aac, "AAC"),
    (Audio::Mp3, "MP3"),
    (Audio::Ac3, "AC-3"),
    (Audio::Flac, "FLAC"),
    (Audio::Pcm, "PCM 24-bit"),
];
pub const DETAILS: [(Detail, &str); 3] = [(Detail::High, "High"), (Detail::Balanced, "Balanced"), (Detail::Small, "Small File")];
pub const FILES: [(File, &str); 4] = [(File::Same, "Same as Clip"), (File::Mp4, "MP4"), (File::Mkv, "MKV"), (File::Mov, "MOV")];
/// The shorter side of the picture, and the frame rate. 0: like the clip
pub const HEIGHTS: [(u32, &str); 6] = [(0, "Same as Clip"), (2160, "2160p"), (1440, "1440p"), (1080, "1080p"), (720, "720p"), (480, "480p")];
pub const RATES: [(u32, &str); 5] = [(0, "Same as Clip"), (120, "120 fps"), (60, "60 fps"), (30, "30 fps"), (24, "24 fps")];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Export {
    pub name: String,
    /// The most megabytes the file may have. 0: any
    pub size: u32,
    pub video: Video,
    pub audio: Audio,
    pub detail: Detail,
    /// Of the shorter side, at most. 0: like the clip
    pub height: u32,
    /// At most. 0: like the clip
    pub fps: u32,
    pub file: File,
}

/// The presets that are always there. The first one changes as little as possible.
pub fn presets() -> Vec<Export> {
    let discord = |name: &str, size| Export { name: name.into(), size, video: Video::Best, audio: Audio::Opus, file: File::Mp4, ..Default::default() };
    vec![
        Export { name: "Like the Clip".into(), ..Default::default() },
        discord("20 MB (Discord)", 20),
        discord("50 MB (Discord Nitro Basic)", 50),
        discord("500 MB (Discord Nitro)", 500),
    ]
}

impl Export {
    /// Whether both do the same, whatever they are called.
    pub fn does_the_same(&self, other: &Export) -> bool {
        Export { name: String::new(), ..self.clone() } == Export { name: String::new(), ..other.clone() }
    }

    /// The video formats to try, the best one first
    pub fn codecs(&self, info: &Info) -> Vec<&'static str> {
        match self.video {
            Video::Av1 => vec!["av1"],
            Video::Hevc => vec!["hevc"],
            Video::H264 => vec!["h264"],
            // The last one for systems whose FFmpeg has no encoder for the others. It exists everywhere.
            Video::Best => vec!["av1", "hevc", "h264"],
            Video::Same => vec![match info.video.as_str() {
                "av1" => "av1",
                "hevc" => "hevc",
                "h264" => "h264",
                _ if self.size > 0 => "h264",
                _ => "vp9",
            }],
        }
    }

    /// The audio format, and how many bits, for a track like this one
    pub fn sound(&self, like: &Sound, small: bool) -> (&'static str, u32) {
        match self.audio {
            Audio::Opus => ("opus", 0),
            Audio::Aac => ("aac", 0),
            Audio::Mp3 => ("mp3", 0),
            Audio::Ac3 => ("ac3", 0),
            Audio::Flac => ("flac", 0),
            Audio::Pcm => ("pcm_s24le", 24),
            Audio::Same => match like.codec.as_str() {
                "opus" => ("opus", 0),
                "mp3" => ("mp3", 0),
                "ac3" => ("ac3", 0),
                // These would take all of the space.
                "flac" if !small => ("flac", like.bits),
                "pcm_s16le" if !small => ("pcm_s16le", 16),
                "pcm_s24le" if !small => ("pcm_s24le", 24),
                _ => ("aac", 0),
            },
        }
    }

    /// The ending of the new file, or why the formats don't go together. `copied`: the picture stays as it is.
    pub fn extension(&self, info: &Info, from: &str, copied: bool) -> Result<String, String> {
        let from = from.to_lowercase();
        let small = self.size > 0;
        let videos: Vec<&str> = if copied { vec![&info.video] } else { self.codecs(info) };
        let sounds: Vec<&str> = info.audio.iter().map(|a| self.sound(a, small).0).collect();
        let misfit = |file: &str| videos.iter().chain(&sounds).copied().find(|c| !holds(file, c));
        let chosen = match self.file {
            File::Same if self.video == Video::Same && self.audio == Audio::Same && !small => return Ok(from),
            File::Same => {
                // A small one is for sharing, and MP4 is what most places take.
                let first = if small { "mp4" } else { from.as_str() };
                return Ok([first, "mp4"].into_iter().find(|f| misfit(f).is_none()).unwrap_or("mkv").into());
            }
            File::Mp4 => "mp4",
            File::Mkv => "mkv",
            File::Mov => "mov",
        };
        match misfit(chosen) {
            Some(codec) => Err(format!("{} files can’t hold {}. Choose another file type or format", chosen.to_uppercase(), label(codec))),
            None => Ok(chosen.into()),
        }
    }

    /// What it does in a few words, such as "AV1 · Opus · MP4"
    pub fn summary(&self) -> String {
        fn of<T: PartialEq + Default>(all: &[(T, &str)], v: &T) -> Option<String> {
            all.iter().find(|(o, _)| o == v && *o != T::default()).map(|(_, l)| (*l).to_owned())
        }
        let size = (self.size > 0).then(|| format!("{} MB", self.size));
        let detail = of(&DETAILS, &self.detail).filter(|_| self.size == 0);
        let all = [size, of(&VIDEOS, &self.video), of(&AUDIOS, &self.audio), detail, of(&HEIGHTS, &self.height), of(&RATES, &self.fps), of(&FILES, &self.file)];
        let all: Vec<String> = all.into_iter().flatten().collect();
        if all.is_empty() {
            "Size, formats, quality".into()
        } else {
            all.join(" · ")
        }
    }

    pub fn checked(mut self) -> Self {
        self.name = self.name.trim().chars().take(60).collect();
        self.size = self.size.min(100_000);
        self
    }
}

/// How people call a format
pub fn label(codec: &str) -> String {
    match codec {
        "av1" => "AV1",
        "hevc" => "H.265",
        "h264" => "H.264",
        "vp9" => "VP9",
        "opus" => "Opus",
        "aac" => "AAC",
        "mp3" => "MP3",
        "ac3" => "AC-3",
        "flac" => "FLAC",
        "pcm_s16le" | "pcm_s24le" => "PCM",
        other => return other.to_uppercase(),
    }
    .into()
}

/// Whether a kind of file can have this inside, as far as FFmpeg writes it
fn holds(file: &str, codec: &str) -> bool {
    match file {
        "mp4" => matches!(codec, "h264" | "hevc" | "av1" | "vp9" | "opus" | "aac" | "mp3" | "ac3" | "flac" | "pcm_s16le" | "pcm_s24le"),
        "mov" => matches!(codec, "h264" | "hevc" | "aac" | "mp3" | "ac3" | "pcm_s16le" | "pcm_s24le"),
        "webm" => matches!(codec, "vp8" | "vp9" | "av1" | "opus" | "vorbis"),
        "ts" => matches!(codec, "h264" | "hevc" | "aac" | "mp3" | "ac3"),
        _ => true,
    }
}

/// How the picture is encoded
#[derive(Clone, Copy, Debug)]
pub(crate) enum How {
    Good(Detail),
    /// So many kbit per second
    Rate(u32),
}

/// FFmpeg's encoders for a format, the best way first. Each has to be tried, as only that shows whether the graphics card can.
pub(crate) fn encoders(codec: &str, how: How) -> Vec<Vec<String>> {
    // Name and speed, the same when the size counts, and the option for the quality with the value that hardly shows a loss
    type Encoder = (&'static [&'static str], &'static [&'static str], &'static [&'static str], u32);
    const NVENC: [&str; 5] = ["-preset", "p6", "-rc", "vbr", "-cq"];
    let all: &[Encoder] = match codec {
        "h264" => &[
            (&["h264_nvenc"], &["h264_nvenc"], &NVENC, 18),
            (&["libx264", "-preset", "fast"], &["libx264", "-preset", "medium"], &["-crf"], 17),
            // For Fedora and openSUSE, whose FFmpeg comes without x264
            (&["libopenh264"], &["libopenh264"], &[], 0),
        ],
        "hevc" => &[
            (&["hevc_nvenc"], &["hevc_nvenc"], &NVENC, 20),
            (
                &["libx265", "-preset", "fast", "-x265-params", "log-level=error"],
                &["libx265", "-preset", "fast", "-x265-params", "log-level=error"],
                &["-crf"],
                18,
            ),
        ],
        "av1" => &[(&["av1_nvenc"], &["av1_nvenc"], &NVENC, 24), (&["libsvtav1", "-preset", "7"], &["libsvtav1", "-preset", "8"], &["-crf"], 22)],
        _ => &[(&["libvpx-vp9", "-b:v", "0", "-row-mt", "1", "-cpu-used", "4"], &["libvpx-vp9", "-row-mt", "1", "-cpu-used", "4"], &["-crf"], 22)],
    };
    let owned = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let one = |(good, quick, option, best): &Encoder| match how {
        How::Good(detail) => {
            let mut a = owned(good);
            let step = match detail {
                Detail::High => 0,
                Detail::Balanced => 1,
                Detail::Small => 2,
            };
            if option.is_empty() {
                a.extend(owned(&["-b:v", ["40M", "16M", "7M"][step as usize]]));
                return a;
            }
            // AV1 and VP9 count to 63, the others to 51.
            let wide = !matches!(codec, "h264" | "hevc");
            a.extend(owned(option));
            a.push((best + step * if wide { 9 } else { 6 }).to_string());
            if option.len() > 1 {
                a.extend(owned(&["-b:v", "0"]));
            }
            a
        }
        How::Rate(kbit) => {
            let mut a = owned(quick);
            if option.len() > 1 {
                a.extend(owned(&NVENC[..4]));
            }
            let rate = |f: f64| format!("{}k", (f64::from(kbit) * f) as u32);
            a.extend(["-b:v".into(), rate(1.0)]);
            // This one refuses a limit for the peaks, and then doesn't start at all.
            if quick[0] != "libsvtav1" {
                a.extend(["-maxrate".into(), rate(1.4), "-bufsize".into(), rate(2.0)]);
            }
            a
        }
    };
    all.iter().map(one).collect()
}

/// The video formats this computer can make, found out by trying. Takes a moment the first time.
pub fn available() -> &'static [&'static str] {
    static FOUND: OnceLock<Vec<&'static str>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let works = |encoder: &Vec<String>| {
            let mut c = Command::new("ffmpeg");
            c.args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "color=s=640x360:r=30", "-frames:v", "2", "-pix_fmt", "yuv420p", "-c:v"]);
            c.args(encoder).args(["-f", "null", "-"]).env("SVT_LOG", "1");
            c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
        };
        ["av1", "hevc", "h264"].into_iter().filter(|c| encoders(c, How::Rate(1000)).iter().any(works)).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(video: &str, audio: &str) -> Info {
        let audio = vec![Sound { name: String::new(), codec: audio.into(), bits: 0 }];
        Info { seconds: 10.0, start: 0.0, size: 1, video: video.into(), ten_bit: false, hdr: false, width: 1920, height: 1080, fps: 60.0, audio }
    }

    #[test]
    fn formats() {
        let discord = &presets()[1];
        let i = info("h264", "flac");
        assert_eq!(
            (discord.codecs(&i), discord.sound(&i.audio[0], true), discord.extension(&i, "mkv", false)),
            (vec!["av1", "hevc", "h264"], ("opus", 0), Ok("mp4".into()))
        );
        let same = Export::default();
        assert_eq!((same.codecs(&i), same.sound(&i.audio[0], false).0, same.extension(&i, "MKV", false)), (vec!["h264"], "flac", Ok("mkv".into())));
        assert_eq!(Export { size: 5, ..same.clone() }.sound(&i.audio[0], true).0, "aac");
        // Somebody's AV1 doesn't fit into MOV: another file, unless exactly that was asked for.
        let av1 = Export { video: Video::Av1, ..same.clone() };
        assert_eq!(av1.extension(&info("h264", "aac"), "mov", false), Ok("mp4".into()));
        assert_eq!(av1.extension(&info("vp9", "opus"), "webm", false), Ok("webm".into()));
        assert_eq!(av1.extension(&info("h264", "vorbis"), "ogm", false), Ok("ogm".into()));
        let mov = Export { file: File::Mov, ..av1 };
        assert!(mov.extension(&i, "mp4", false).unwrap_err().contains("MOV files can’t hold AV1"));
        assert!(Export { file: File::Mov, audio: Audio::Opus, ..same.clone() }.extension(&i, "mp4", true).is_err());
        assert!(mov.extension(&info("h264", "aac"), "mp4", true).is_ok(), "the picture stays H.264");
    }

    #[test]
    fn words() {
        assert_eq!(presets()[1].summary(), "20 MB · AV1, or H.265 · Opus · MP4");
        assert_eq!(Export { detail: Detail::Small, fps: 30, ..Default::default() }.summary(), "Small File · 30 fps");
        assert!(presets()[0].does_the_same(&Export::default()) && !presets()[1].does_the_same(&presets()[2]));
    }

    #[test]
    fn asks_encoders_for_what_they_can() {
        let svt = &encoders("av1", How::Rate(3000))[1];
        assert_eq!(svt.join(" "), "libsvtav1 -preset 8 -b:v 3000k");
        assert_eq!(encoders("hevc", How::Rate(1000))[0].join(" "), "hevc_nvenc -preset p6 -rc vbr -b:v 1000k -maxrate 1400k -bufsize 2000k");
        assert_eq!(encoders("h264", How::Good(Detail::High))[0].join(" "), "h264_nvenc -preset p6 -rc vbr -cq 18 -b:v 0");
        assert_eq!(encoders("av1", How::Good(Detail::Balanced))[1].join(" "), "libsvtav1 -preset 7 -crf 31");
        assert_eq!(encoders("h264", How::Good(Detail::Small))[2].join(" "), "libopenh264 -b:v 7M");
    }

    #[test]
    fn presets_are_kept() {
        let mine = Export { name: "Mine".into(), size: 8, video: Video::Hevc, audio: Audio::Mp3, detail: Detail::Small, height: 720, fps: 30, file: File::Mkv };
        let text = serde_json::to_string(&mine).unwrap();
        assert_eq!(serde_json::from_str::<Export>(&text).unwrap(), mine);
        assert_eq!(serde_json::from_str::<Export>(r#"{"name":"Old"}"#).unwrap(), Export { name: "Old".into(), ..Default::default() });
    }
}
