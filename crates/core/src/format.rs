//! Which video and audio go together in which file, and what can play them.

use serde::{Deserialize, Serialize};

macro_rules! choices {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $id:literal, $label:literal;)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $id)] $variant),* }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),*];
            pub fn id(self) -> &'static str { match self { $($name::$variant => $id),* } }
            pub fn label(self) -> &'static str { match self { $($name::$variant => $label),* } }
        }
    };
}

choices! { Container { Mp4 = "mp4", "MP4"; Mov = "mov", "MOV"; Mkv = "mkv", "MKV"; Webm = "webm", "WebM"; } }
choices! { Video { H264 = "h264", "H.264"; Hevc = "hevc", "HEVC"; Av1 = "av1", "AV1"; Vp9 = "vp9", "VP9"; } }
choices! {
    /// The ids are the ones the engine uses.
    Audio {
        Pcm24 = "pcm_s24", "PCM 24-bit"; Pcm16 = "pcm_s16", "PCM 16-bit"; Flac = "flac", "FLAC";
        Mp3 = "mp3", "MP3"; Ac3 = "ac3", "AC-3"; Aac = "aac", "AAC"; Opus = "opus", "Opus";
    }
}

impl Container {
    /// FFmpeg refuses AV1, VP9, FLAC and Opus in MOV.
    pub fn video(self) -> &'static [Video] {
        match self {
            Container::Mp4 | Container::Mkv => Video::ALL,
            Container::Mov => &[Video::H264, Video::Hevc],
            Container::Webm => &[Video::Av1, Video::Vp9],
        }
    }

    pub fn audio(self) -> &'static [Audio] {
        match self {
            Container::Mp4 | Container::Mkv => Audio::ALL,
            Container::Mov => &[Audio::Pcm24, Audio::Pcm16, Audio::Mp3, Audio::Ac3, Audio::Aac],
            Container::Webm => &[Audio::Opus],
        }
    }
}

impl Video {
    pub fn has_ten_bit(self) -> bool {
        matches!(self, Video::Hevc | Video::Av1)
    }
}

impl Audio {
    /// Formats that only Kinescope's own build of the engine has.
    pub fn needs_our_engine(self) -> bool {
        matches!(self, Audio::Pcm24 | Audio::Pcm16 | Audio::Flac | Audio::Ac3)
    }

    fn is_pcm(self) -> bool {
        matches!(self, Audio::Pcm24 | Audio::Pcm16)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Format {
    pub container: Container,
    pub video: Video,
    pub audio: Audio,
    pub ten_bit: bool,
    /// Bright highlights as on an HDR display. More than 10-bit color, and only for displays recorded by name.
    pub hdr: bool,
}

impl Default for Format {
    fn default() -> Self {
        Preset::Everyday.format()
    }
}

impl Format {
    /// The closest format that can really be written: the container wins, then what it can't hold is replaced.
    pub fn fitted(mut self) -> Self {
        if !self.container.video().contains(&self.video) {
            self.video = if self.container == Container::Webm { Video::Av1 } else { Video::Hevc };
        }
        if !self.container.audio().contains(&self.audio) {
            self.audio = self.container.audio()[0];
        }
        self.ten_bit &= self.video.has_ten_bit();
        self.hdr &= self.video.has_ten_bit();
        self
    }

    pub fn preset(&self) -> Option<Preset> {
        Preset::ALL.iter().copied().find(|p| p.format() == *self)
    }

    pub fn summary(&self) -> String {
        format!("{}, {}{} and {}", self.container.label(), self.video.label(), self.depth(), self.audio.label())
    }

    fn depth(&self) -> &'static str {
        match self {
            Format { hdr: true, .. } => " HDR",
            Format { ten_bit: true, .. } => " 10-bit",
            _ => "",
        }
    }

    pub fn works_with(&self) -> [(Target, Result<(), &'static str>); 4] {
        Target::ALL.map(|t| (t, t.check(self)))
    }
}

choices! { Preset { Everyday = "everyday", "Everyday"; Editing = "editing", "Editing"; Small = "small", "Small Files"; Archive = "archive", "Archive"; } }

impl Preset {
    pub fn format(self) -> Format {
        let (container, video, audio) = match self {
            Preset::Everyday => (Container::Mp4, Video::H264, Audio::Aac),
            // The free DaVinci Resolve on Linux reads neither H.264, HEVC nor AAC.
            Preset::Editing => (Container::Mp4, Video::Av1, Audio::Pcm24),
            Preset::Small => (Container::Mp4, Video::Av1, Audio::Opus),
            Preset::Archive => (Container::Mkv, Video::Hevc, Audio::Flac),
        };
        Format { container, video, audio, ten_bit: false, hdr: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Browsers,
    Phones,
    ResolveFree,
    Kdenlive,
}

impl Target {
    pub const ALL: [Target; 4] = [Target::Browsers, Target::Phones, Target::ResolveFree, Target::Kdenlive];

    pub fn label(self) -> &'static str {
        match self {
            Target::Browsers => "Web Browsers",
            Target::Phones => "Phones and TVs",
            Target::ResolveFree => "DaVinci Resolve (Free)",
            Target::Kdenlive => "Kdenlive",
        }
    }

    fn check(self, f: &Format) -> Result<(), &'static str> {
        let fail = |bad: bool, why| if bad { Err(why) } else { Ok(()) };
        match self {
            Target::Browsers => {
                fail(!matches!(f.container, Container::Mp4 | Container::Webm), "Needs MP4 or WebM")?;
                fail(f.video == Video::Hevc, "HEVC does not play in every browser")?;
                fail(f.audio.is_pcm() || f.audio == Audio::Ac3, "The audio may be silent")?;
                fail(f.hdr, "HDR may look pale")
            }
            Target::Phones => {
                fail(f.container != Container::Mp4, "Needs MP4")?;
                fail(!matches!(f.video, Video::H264 | Video::Hevc), "Needs a newer device")?;
                fail(!matches!(f.audio, Audio::Aac | Audio::Mp3 | Audio::Ac3), "The audio may be silent")
            }
            Target::ResolveFree => {
                fail(f.video != Video::Av1, "Needs AV1 video on Linux")?;
                fail(f.container != Container::Mp4, "Needs MP4 for AV1")?;
                fail(!(f.audio.is_pcm() || matches!(f.audio, Audio::Flac | Audio::Mp3)), "Needs PCM, FLAC or MP3 audio")
            }
            Target::Kdenlive => fail(f.hdr, "HDR may look pale"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_can_be_written_and_are_recognized() {
        for p in Preset::ALL {
            assert_eq!(p.format(), p.format().fitted());
            assert_eq!(p.format().preset(), Some(*p));
        }
    }

    #[test]
    fn every_combination_ends_up_valid() {
        for &container in Container::ALL {
            for &video in Video::ALL {
                for &audio in Audio::ALL {
                    let f = Format { container, video, audio, ten_bit: true, hdr: true }.fitted();
                    assert_eq!(f.container, container);
                    assert!(container.video().contains(&f.video) && container.audio().contains(&f.audio));
                    assert_eq!((f.ten_bit, f.hdr), (f.video.has_ten_bit(), f.video.has_ten_bit()));
                }
            }
        }
    }

    #[test]
    fn editing_preset_suits_editors() {
        let checks = Preset::Editing.format().works_with();
        assert!(checks.iter().any(|(t, r)| *t == Target::ResolveFree && r.is_ok()));
        assert!(Preset::Everyday.format().works_with().iter().any(|(t, r)| *t == Target::ResolveFree && r.is_err()));
    }
}
