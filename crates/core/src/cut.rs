//! Cutting clips: what to keep, and how FFmpeg does it.

use crate::clips::{file, run, strings, Info, Sound, TONES};
use crate::export::{self, Audio, Detail, Export, How, Video};
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

/// The shortest piece, in seconds
const SHORTEST: f64 = 0.1;

/// A part of a lane
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub from: f64,
    pub to: f64,
    /// In percent. For the picture only whether it stays
    pub level: u32,
}

/// One line of the timeline: pieces without gaps from the beginning of the clip to its end
#[derive(Clone, Debug, PartialEq)]
pub struct Lane(pub Vec<Piece>);

impl Lane {
    pub fn new(seconds: f64) -> Self {
        Lane(vec![Piece { from: 0.0, to: seconds, level: 100 }])
    }

    /// The piece at a moment
    pub fn at(&self, t: f64) -> usize {
        self.0.iter().position(|p| t < p.to).unwrap_or(self.0.len() - 1)
    }

    /// Makes two pieces of one. False: too close to an end of it.
    pub fn split(&mut self, t: f64) -> bool {
        let i = self.at(t);
        let p = self.0[i];
        if t - p.from < SHORTEST || p.to - t < SHORTEST {
            return false;
        }
        self.0[i].to = t;
        self.0.insert(i + 1, Piece { from: t, ..p });
        true
    }

    /// Moves the end of a piece, which is where the next one begins.
    pub fn move_end(&mut self, i: usize, t: f64) {
        let Some(next) = self.0.get(i + 1).copied() else { return };
        let t = t.clamp(self.0[i].from + SHORTEST, next.to - SHORTEST);
        self.0[i].to = t;
        self.0[i + 1].from = t;
    }

    /// Puts a piece together with its neighbors of the same level, so that no needless cuts stay.
    pub fn join(&mut self) {
        self.0.dedup_by(|next, p| {
            let same = next.level == p.level;
            if same {
                p.to = next.to;
            }
            same
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// Where it is in the file
    pub index: usize,
    pub name: String,
    pub on: bool,
    pub volume: u32,
    pub lane: Lane,
}

/// What to show of the picture, in its pixels
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Crop {
    /// The largest with these proportions, in the middle. FFmpeg needs even numbers.
    pub fn with_shape(info: &Info, width: u32, height: u32) -> Self {
        let scale = (f64::from(info.width) / f64::from(width)).min(f64::from(info.height) / f64::from(height));
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let (w, h) = (even(f64::from(width) * scale).min(info.width & !1), even(f64::from(height) * scale).min(info.height & !1));
        Crop { x: ((info.width - w) / 2) & !1, y: ((info.height - h) / 2) & !1, width: w, height: h }
    }
}

/// Everything somebody changed. The clip itself stays as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub start: f64,
    pub end: f64,
    pub picture: Lane,
    /// In the order they will have
    pub tracks: Vec<Track>,
    pub crop: Option<Crop>,
    /// On at first, as most places only play the first track.
    pub mix: bool,
}

impl Edit {
    pub fn new(info: &Info) -> Self {
        let track = |(i, a): (usize, &Sound)| Track {
            index: i,
            name: if a.name.is_empty() { format!("Track {}", i + 1) } else { a.name.clone() },
            on: true,
            volume: 100,
            lane: Lane::new(info.seconds),
        };
        let tracks = info.audio.iter().enumerate().map(track).collect();
        Edit { start: 0.0, end: info.seconds, picture: Lane::new(info.seconds), tracks, crop: None, mix: true }
    }

    /// The parts that stay, in order. Those that touch are one.
    pub fn kept(&self) -> Vec<(f64, f64)> {
        let mut kept: Vec<(f64, f64)> = Vec::new();
        for p in self.picture.0.iter().filter(|p| p.level > 0) {
            let (from, to) = (p.from.max(self.start), p.to.min(self.end));
            match kept.last_mut() {
                Some(last) if to > from && from - last.1 < 1e-6 => last.1 = to,
                _ if to - from >= 0.02 => kept.push((from, to)),
                _ => {}
            }
        }
        kept
    }

    /// How long the new clip will be
    pub fn length(&self) -> f64 {
        self.kept().iter().map(|(a, b)| b - a).sum()
    }

    /// Where playing goes on, if this moment won't be in the new clip. None: it will, or nothing comes after it.
    pub fn skip(&self, t: f64) -> Option<f64> {
        let kept = self.kept();
        if kept.iter().any(|(a, b)| (a - 1e-6..*b).contains(&t)) {
            return None;
        }
        kept.iter().map(|k| k.0).find(|a| *a > t)
    }

    /// The tracks that are on, with the volume of each part
    pub fn heard(&self) -> Vec<Voice> {
        let voice = |t: &Track| Voice {
            index: t.index,
            name: t.name.clone(),
            parts: t.lane.0.iter().map(|p| Piece { level: p.level * t.volume / 100, ..*p }).collect(),
        };
        self.tracks.iter().filter(|t| t.on).map(voice).collect()
    }

    pub fn cut(&self, exact: bool, export: &Export) -> Cut {
        let limit = (export.size > 0).then(|| u64::from(export.size) * 1_000_000);
        Cut { parts: self.kept(), exact, tracks: self.heard(), mix: self.mix, crop: self.crop, limit, export: export.clone() }
    }
}

/// A track in the new clip
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub index: usize,
    pub name: String,
    /// Empty: as it is
    pub parts: Vec<Piece>,
}

impl Voice {
    pub fn is_plain(&self) -> bool {
        self.parts.iter().all(|p| p.level == 100)
    }

    /// FFmpeg's filters for its volume between two moments. Empty: it stays as it is.
    fn volume(&self, from: f64, to: f64) -> String {
        let inside: Vec<_> = self.parts.iter().filter(|p| p.to > from && p.from < to && p.level != 100).collect();
        if inside.is_empty() {
            return String::new();
        }
        // Volume changes with whole blocks of sound, so they have to be small.
        let mut all = String::from(",asetnsamples=n=256:p=0");
        for p in &inside {
            let (a, b) = (p.from - from, p.to - from);
            all += &format!(",volume={:.2}:enable='gte(t,{a:.4})*lt(t,{b:.4})'", f64::from(p.level) / 100.0);
        }
        if inside.iter().any(|p| p.level > 100) {
            all += ",alimiter=limit=0.97:level=0";
        }
        all
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cut {
    /// From and to, in order
    pub parts: Vec<(f64, f64)>,
    /// Exactly there, which means encoding the picture again. Otherwise it starts at the key frame before.
    pub exact: bool,
    /// Which audio tracks, in their new order
    pub tracks: Vec<Voice>,
    /// All of them in one
    pub mix: bool,
    pub crop: Option<Crop>,
    /// The most bytes the file may have. The picture gets as good as that allows, and the audio becomes one track.
    pub limit: Option<u64>,
    /// The formats, and the largest picture
    pub export: Export,
}

/// The last moment before `at` where a cut without encoding can start. Usually up to two seconds earlier.
pub fn key_frame(path: &Path, info: &Info, at: f64) -> Result<f64, String> {
    if at <= 0.0 {
        return Ok(0.0);
    }
    // Rarely, they are far apart.
    for back in [5.0, 30.0, f64::MAX] {
        let from = (at - back).max(0.0);
        let range = format!("{:.3}%{:.3}", from + info.start, at + info.start + 0.2);
        let mut args =
            strings(&["-v", "error", "-select_streams", "v:0", "-read_intervals", &range, "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"]);
        args.push(file(path));
        let out = String::from_utf8_lossy(&run("ffprobe", &args)?).into_owned();
        let keys = out.lines().filter_map(|l| l.split_once(',')).filter(|(_, flags)| flags.starts_with('K')).filter_map(|(t, _)| t.parse::<f64>().ok());
        if let Some(best) = keys.map(|t| t - info.start).filter(|t| *t <= at + 0.001).reduce(f64::max) {
            return Ok(best.max(0.0));
        }
        if from == 0.0 {
            break;
        }
    }
    Ok(0.0)
}

/// What fits into a file of limited size
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// For the picture, per second
    pub kbit: u32,
}

impl Cut {
    pub fn length(&self) -> f64 {
        self.parts.iter().map(|(a, b)| b - a).sum()
    }

    /// The picture before anything makes it smaller
    fn shape(&self, info: &Info) -> (u32, u32) {
        self.crop.map_or((info.width, info.height), |c| (c.width, c.height))
    }

    /// The shorter side, as large as the options allow
    fn side(&self, info: &Info) -> u32 {
        let (w, h) = self.shape(info);
        let side = w.min(h);
        if self.export.height == 0 {
            side
        } else {
            side.min(self.export.height)
        }
    }

    fn rate(&self, info: &Info) -> f64 {
        if self.export.fps == 0 {
            info.fps
        } else {
            info.fps.min(self.export.fps.into())
        }
    }

    /// The size of the picture when its shorter side has so many pixels. FFmpeg needs even numbers.
    fn scaled(&self, info: &Info, side: u32) -> (u32, u32) {
        let (width, height) = self.shape(info);
        let now = width.min(height);
        let other = |v: u32| if side == now { v & !1 } else { ((f64::from(v) * f64::from(side) / f64::from(now) / 2.0).round() as u32 * 2).max(2) };
        (other(width), other(height))
    }

    /// The size and frame rate without a limit for the file
    pub fn picture(&self, info: &Info) -> (u32, u32, f64) {
        let (w, h) = self.scaled(info, self.side(info));
        (w, h, self.rate(info))
    }

    fn keeps_picture(&self, info: &Info) -> bool {
        let (w, h) = self.shape(info);
        self.parts.len() == 1 && self.crop.is_none() && self.side(info) == w.min(h) && info.fps - self.rate(info) < 0.5
    }

    /// Whether the picture can stay as it is. Then it's done at once, and nothing gets worse.
    pub fn can_copy(&self, info: &Info) -> bool {
        let e = &self.export;
        let format = e.video == Video::Same || e.codecs(info).contains(&info.video.as_str());
        self.keeps_picture(info) && format && e.detail == Detail::High
    }

    /// Whether the limit is no problem even without encoding again. Nothing looks better than that.
    pub fn fits_as_it_is(&self, info: &Info) -> bool {
        // What plays in even fewer places than what was asked for, stays out.
        let plays = !info.ten_bit && self.export.codecs(info).contains(&info.video.as_str());
        let size = info.size as f64 / info.seconds * self.length();
        !self.exact && self.keeps_picture(info) && plays && self.limit.is_some_and(|l| info.size > 0 && size < l as f64 * 0.95)
    }

    /// Whether saving will leave the picture as it is
    pub fn copies(&self, info: &Info) -> bool {
        !self.exact && if self.limit.is_some() { self.fits_as_it_is(info) } else { self.can_copy(info) }
    }

    /// The ending of the new file, or why there can't be one
    pub fn extension(&self, info: &Info, from: &Path) -> Result<String, String> {
        let mut info = info.clone();
        // Only what is heard has to fit.
        info.audio = self.tracks.iter().filter_map(|t| info.audio.get(t.index).cloned()).collect();
        self.export.extension(&info, &from.extension().unwrap_or_default().to_string_lossy(), self.copies(&info))
    }

    /// The ways to do it, as FFmpeg's arguments. If one fails, the next may work. `room`: a little less than 1 when the
    /// last try came out larger than the limit.
    pub fn ways(&self, from: &Path, info: &Info, to: &Path, room: f64) -> Result<Vec<Vec<OsString>>, String> {
        if self.parts.is_empty() {
            return Err("Nothing is left of the clip".into());
        }
        let mut ways = Vec::new();
        if self.copies(info) && room == 1.0 {
            ways.push(self.arguments(from, info, to, &info.video, None, ""));
            if self.limit.is_none() {
                return Ok(ways);
            }
        }
        let mut plain = Vec::new();
        let mut too_long = String::new();
        for codec in self.export.codecs(info) {
            let (filter, how) = if self.limit.is_some() {
                // What fits as AV1 may be too long for H.264.
                let fit = match self.fit(info, codec, room) {
                    Ok(f) => f,
                    Err(e) => {
                        too_long = e;
                        continue;
                    }
                };
                (self.filter(info, (fit.width, fit.height), Some(fit.fps)), How::Rate(fit.kbit))
            } else {
                let (w, h, fps) = self.picture(info);
                (self.filter(info, (w, h), (info.fps - fps >= 0.5).then_some(fps)), How::Good(self.export.detail))
            };
            for e in export::encoders(codec, how) {
                if info.hdr && !self.keeps_depth(info, codec) {
                    let with = if filter.is_empty() { TONES.into() } else { format!("{filter},{TONES}") };
                    ways.push(self.arguments(from, info, to, codec, Some(&e), &with));
                    // Not every FFmpeg has these filters.
                    plain.push(self.arguments(from, info, to, codec, Some(&e), &filter));
                } else {
                    ways.push(self.arguments(from, info, to, codec, Some(&e), &filter));
                }
            }
        }
        ways.extend(plain);
        if ways.is_empty() {
            Err(too_long)
        } else {
            Ok(ways)
        }
    }

    /// Cropping, the size and the frame rate. Empty: nothing of that
    fn filter(&self, info: &Info, (width, height): (u32, u32), fps: Option<f64>) -> String {
        let (w, h) = self.shape(info);
        let crop = self.crop.map(|c| format!("crop={}:{}:{}:{}", c.width, c.height, c.x, c.y));
        // One pixel less because of an odd number is up to the encoder.
        let scale = (self.limit.is_some() || (width, height) != (w & !1, h & !1)).then(|| format!("scale={width}:{height}"));
        [crop, scale, fps.map(|f| format!("fps={f}"))].into_iter().flatten().collect::<Vec<_>>().join(",")
    }

    /// Whether 10 bits, and with them HDR, stay. Small files are for sharing, and H.264 with it plays almost nowhere.
    fn keeps_depth(&self, info: &Info, codec: &str) -> bool {
        info.ten_bit && self.limit.is_none() && (codec != "h264" || info.video == "h264")
    }

    /// How much room to aim for next, after a file of `size` bytes with `room`. None: it is small enough
    ///
    /// Encoders only roughly keep to a rate. AV1 can be at almost twice of it in a clip of a few seconds.
    pub fn less(&self, room: f64, size: u64) -> Option<f64> {
        let limit = self.limit.filter(|l| size > *l)? as f64;
        Some(room * (limit / size as f64 * 0.95).clamp(0.3, 0.9))
    }

    /// How good the picture can be within the limit
    pub fn fit(&self, info: &Info, codec: &str, room: f64) -> Result<Fit, String> {
        let limit = self.limit.ok_or("no limit")? as f64;
        let audio = self.tracks.first().and_then(|t| info.audio.get(t.index)).map_or(0.0, |a| match self.export.sound(a, true).0 {
            "opus" => 96.0,
            "mp3" => 160.0,
            "ac3" => 192.0,
            "flac" => 1100.0,
            "pcm_s24le" => 2304.0,
            _ => 128.0,
        });
        // The container itself needs some space too.
        let video = limit * 8.0 / 1000.0 * 0.96 * room / self.length() - audio;
        // The newer formats need less for the same picture.
        let thrift = match codec {
            "av1" => 0.55,
            "hevc" => 0.65,
            _ => 1.0,
        };
        if video < 200.0 * thrift {
            return Err("This is too long for that size. Keep less of it, or choose a larger size".into());
        }
        // The shorter side says how sharp it is, also for upright pictures.
        let side = self.side(info);
        let size = |s: u32| self.scaled(info, s);
        // Enough bits for each pixel, or a smaller picture looks better.
        let pixels = |s: u32, fps: f64| f64::from(size(s).0) * f64::from(size(s).1) * fps;
        let suits = |s: u32, fps: f64| video * 1000.0 / pixels(s, fps) >= 0.04 * thrift;
        let sides = [side, 1440, 1080, 900, 720, 540, 480, 360].into_iter().filter(|s| *s <= side);
        // More than 60 only for those who ask for it
        let fps = self.rate(info).min(if self.export.fps > 60 { 1000.0 } else { 60.0 });
        let found = sides.clone().find(|s| *s >= 720.min(side) && suits(*s, fps)).map(|s| (s, fps));
        let found = found.or_else(|| sides.clone().find(|s| suits(*s, fps.min(30.0))).map(|s| (s, fps.min(30.0))));
        let (s, fps) = found.unwrap_or((360.min(side), fps.min(30.0)));
        // More than this makes nothing better, only larger.
        let most = pixels(s, fps) * 0.25 * thrift / 1000.0;
        Ok(Fit { width: size(s).0, height: size(s).1, fps, kbit: video.min(most.max(1000.0)) as u32 })
    }

    /// `codec`: the format of the new picture. `encoder`: None keeps it as it is.
    fn arguments(&self, from: &Path, info: &Info, to: &Path, codec: &str, encoder: Option<&[String]>, filter: &str) -> Vec<OsString> {
        let small = self.limit.is_some();
        let mixed = (self.mix || small) && self.tracks.len() > 1;
        let several = self.parts.len() > 1;
        let mut a = strings(&["-v", "error", "-nostdin", "-y", "-progress", "pipe:1"]);
        // Each part is an input of its own, so nothing in between has to be read.
        for (start, end) in &self.parts {
            a.extend(strings(&["-ss", &format!("{start:.6}")]));
            if several {
                a.extend(strings(&["-t", &format!("{:.6}", end - start)]));
            }
            a.push("-i".into());
            a.push(file(from));
        }
        let mut add = |args: &[&str]| a.extend(strings(args));
        if !several {
            add(&["-t", &format!("{:.6}", self.length())]);
        }
        // The format that each track gets
        let sounds: Vec<(&str, u32)> = self.tracks.iter().map(|t| info.audio.get(t.index).map_or(("aac", 0), |a| self.export.sound(a, small))).collect();
        let stays = |t: &Voice, new: &str| info.audio.get(t.index).is_some_and(|a| self.export.audio == Audio::Same || a.codec == new);
        let copy_audio = !several && !mixed && !small && self.tracks.iter().zip(&sounds).all(|(t, s)| t.is_plain() && stays(t, s.0));

        let mut graph = Vec::new();
        let mut voices: Vec<String> = Vec::new();
        if !copy_audio {
            for (n, voice) in self.tracks.iter().enumerate() {
                for (i, (from, to)) in self.parts.iter().enumerate() {
                    let long = to - from;
                    // Exactly as long as the picture, and without a click where the parts meet
                    let ends = if several { format!(",afade=t=in:d=0.005,afade=t=out:st={:.4}:d=0.005", (long - 0.005).max(0.0)) } else { String::new() };
                    let volume = voice.volume(*from, *to);
                    graph.push(format!(
                        "[{i}:a:{}]aresample=async=1:first_pts=0{volume},apad=whole_dur={long:.6},atrim=0:{long:.6}{ends}[p{i}t{n}]",
                        voice.index
                    ));
                }
                voices.push(if several { format!("[t{n}]") } else { format!("[p0t{n}]") });
            }
        }
        if several {
            let inputs = |i: usize| format!("[{i}:v:0]") + &(0..self.tracks.len()).map(|n| format!("[p{i}t{n}]")).collect::<String>();
            let all: String = (0..self.parts.len()).map(inputs).collect();
            graph.push(format!("{all}concat=n={}:v=1:a={}[joined]{}", self.parts.len(), self.tracks.len(), voices.concat()));
            graph.push(format!("[joined]{}[picture]", if filter.is_empty() { "null" } else { filter }));
        }
        if mixed {
            graph.push(format!("{}{MIX}[mix]", voices.concat()).replace("{n}", &voices.len().to_string()));
            voices = vec!["[mix]".into()];
        }
        if !graph.is_empty() {
            add(&["-filter_complex", &graph.join(";")]);
        }
        add(&["-map", if several { "[picture]" } else { "0:v:0" }]);
        if copy_audio {
            self.tracks.iter().for_each(|t| add(&["-map", &format!("0:a:{}", t.index)]));
            // Without the second one, the sound would start at the key frame before, even when the picture doesn't.
            add(&["-c:a", "copy", "-copypriorss:a", "0"]);
        }
        for (i, voice) in voices.iter().enumerate() {
            add(&["-map", voice]);
            for (option, value) in audio_codec(sounds[i], mixed, small) {
                add(&[&format!("{option}:a:{i}"), value]);
            }
        }
        add(&["-c:v"]);
        match encoder {
            Some(e) => e.iter().for_each(|a| add(&[a])),
            None => add(&["copy"]),
        }
        if !filter.is_empty() && !several {
            add(&["-vf", filter]);
        }
        if let Some(e) = encoder {
            let deep = self.keeps_depth(info, codec);
            if deep {
                add(&["-pix_fmt", if e[0].ends_with("nvenc") { "p010le" } else { "yuv420p10le" }]);
            } else if small || info.ten_bit || codec != info.video {
                add(&["-pix_fmt", "yuv420p"]);
            }
            if deep && info.hdr {
                add(&["-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"]);
            }
        }
        // Otherwise some players don't take the file.
        if codec == "hevc" && !to.extension().is_some_and(|e| e == "mkv" || e == "ts") {
            add(&["-tag:v", "hvc1"]);
        }
        let mix = self.tracks.iter().map(|t| t.name.as_str()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" + ");
        let names: Vec<&str> = if mixed { vec![&mix] } else { self.tracks.iter().map(|t| t.name.as_str()).collect() };
        for (i, name) in names.iter().enumerate() {
            // Which of the two is shown depends on the program.
            for key in ["title", "handler_name"] {
                add(&[&format!("-metadata:s:a:{i}"), &format!("{key}={name}")]);
            }
            add(&[&format!("-disposition:a:{i}"), if i == 0 { "default" } else { "0" }]);
        }
        add(&["-avoid_negative_ts", "make_zero"]);
        if to.extension().is_some_and(|e| e == "mp4" || e == "mov") {
            add(&["-movflags", "+faststart"]);
        }
        a.push(file(to));
        a
    }
}

const MIX: &str = "amix=inputs={n}:normalize=0:dropout_transition=0,alimiter=limit=0.97:level=0";

/// The encoder's default since FFmpeg 9.1, nmr, can get stuck forever on some sounds.
const AAC: (&str, &str) = ("-aac_coder", "twoloop");

/// FFmpeg's options for an audio format. `mixed`: several tracks in one
fn audio_codec((codec, _): (&str, u32), mixed: bool, small: bool) -> Vec<(&'static str, &'static str)> {
    let rate = |small_one, mix, one| {
        if small {
            small_one
        } else if mixed {
            mix
        } else {
            one
        }
    };
    match codec {
        "opus" => vec![("-c", "libopus"), ("-b", rate("96k", "192k", "160k"))],
        "mp3" => vec![("-c", "libmp3lame"), ("-b", rate("160k", "256k", "256k"))],
        "ac3" => vec![("-c", "ac3"), ("-b", rate("192k", "384k", "384k"))],
        "flac" => vec![("-c", "flac")],
        "pcm_s16le" => vec![("-c", "pcm_s16le")],
        // FFmpeg 6 says 32 bits in MP4 files without the second one, and then there is only noise.
        "pcm_s24le" => vec![("-c", "pcm_s24le"), ("-bits_per_raw_sample", "24")],
        _ => vec![("-c", "aac"), ("-b", rate("128k", "256k", "192k")), AAC],
    }
}

/// Mixes audio tracks into a file of their own, to listen to them before cutting. As FFmpeg's arguments
pub fn listen(from: &Path, tracks: &[Voice], to: &Path) -> Vec<OsString> {
    let mut a = strings(&["-v", "error", "-nostdin", "-y", "-i"]);
    a.push(file(from));
    // Filled up at the beginning, so that it starts together with the picture
    let one = |(n, t): (usize, &Voice)| format!("[0:a:{}]aresample=48000:async=1:first_pts=0{}[t{n}];", t.index, t.volume(0.0, f64::MAX));
    let each: String = tracks.iter().enumerate().map(one).collect();
    let all: String = (0..tracks.len()).map(|n| format!("[t{n}]")).collect();
    let filter = format!("{each}{all}{}[mix]", MIX.replace("{n}", &tracks.len().to_string()));
    a.extend(strings(&["-filter_complex", &filter, "-map", "[mix]", "-ac", "2", "-c:a", "flac", "-sample_fmt", "s16", "-compression_level", "0"]));
    a.extend(strings(&["-f", "matroska"]));
    a.push(file(to));
    a
}

/// Makes a copy that is easy to play, for looking at a clip that is too much for this computer. Several ways, best first
pub fn lighter(from: &Path, info: &Info, to: &Path) -> Vec<Vec<OsString>> {
    const MOST: f64 = 1920.0 * 1080.0;
    const ENCODERS: [&[&str]; 3] = [
        &["h264_nvenc", "-preset", "p2", "-rc", "vbr", "-cq", "23", "-b:v", "0", "-bf", "0"],
        &["libx264", "-preset", "ultrafast", "-tune", "fastdecode", "-crf", "20"],
        &["libopenh264", "-b:v", "14M"],
    ];
    let (w, h) = (f64::from(info.width.max(1)), f64::from(info.height.max(1)));
    let less = (MOST / (w * h)).sqrt().min(1.0);
    let even = |x: f64| ((x * less / 2.0).round() as u32 * 2).max(2);
    let scale = format!("scale={}:{},", even(w), even(h));
    let plain = format!("{scale}format=yuv420p");
    let filters = if info.hdr { vec![format!("{scale}{TONES}"), plain] } else { vec![plain] };
    let one = |filter: &str, encoder: &[&str]| {
        // Decoding on the graphics card, if it can
        let mut a = strings(&["-v", "error", "-nostdin", "-y", "-hwaccel", "auto", "-i"]);
        a.push(file(from));
        a.extend(strings(&["-map", "0:v:0", "-map", "0:a:0?", "-vf", filter, "-fps_mode", "passthrough", "-c:v"]));
        a.extend(strings(encoder));
        // Many key frames, for quick jumps
        a.extend(strings(&["-g", "30", "-c:a", "copy", "-f", "matroska"]));
        a.push(file(to));
        a
    };
    filters.iter().flat_map(|f| ENCODERS.iter().map(move |e| (f, e))).map(|(f, e)| one(f, e)).collect()
}

/// How loud a track is over time, from 0 to 1. `go_on` is asked now and then.
pub fn waveform(path: &Path, track: usize, seconds: f64, count: usize, go_on: impl Fn() -> bool) -> Vec<f32> {
    const RATE: f64 = 8000.0;
    let mut loud = vec![0f32; count];
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-i"]).arg(file(path));
    c.args(["-map", &format!("0:a:{track}"), "-af", "aresample=8000:async=1:first_pts=0", "-ac", "1", "-f", "s16le", "pipe:1"]);
    let Ok(mut child) = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return loud };
    let mut out = child.stdout.take().expect("asked for");
    let (mut block, mut filled, mut n) = (vec![0u8; 1 << 16], 0, 0usize);
    while go_on() {
        let Ok(got @ 1..) = out.read(&mut block[filled..]) else { break };
        filled += got;
        // Half a sample may be left for the next time.
        let whole = filled & !1;
        for s in block[..whole].as_chunks::<2>().0 {
            let i = (n as f64 / RATE / seconds * count as f64) as usize;
            if let Some(l) = loud.get_mut(i) {
                *l = l.max(f32::from(i16::from_le_bytes(*s)).abs() / 32768.0);
            }
            n += 1;
        }
        block.copy_within(whole..filled, 0);
        filled -= whole;
    }
    let _ = child.kill();
    let _ = child.wait();
    loud
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(seconds: f64) -> Info {
        let sound = Sound { name: String::new(), codec: "aac".into(), bits: 0 };
        let (video, audio) = ("h264".into(), vec![sound.clone(), sound]);
        Info { seconds, start: 0.0, size: 150_000_000, video, ten_bit: false, hdr: false, width: 2560, height: 1440, fps: 60.0, audio }
    }

    #[test]
    fn lanes() {
        let mut l = Lane::new(10.0);
        assert!(l.split(4.0) && l.split(6.0) && !l.split(4.05));
        assert_eq!((l.at(0.0), l.at(4.0), l.at(5.9), l.at(99.0)), (0, 1, 1, 2));
        l.move_end(0, 7.0);
        assert_eq!(l.0[0].to, l.0[1].from);
        assert!(l.0[1].from < 6.0);
        l.0[1].level = 0;
        l.join();
        assert_eq!(l.0.len(), 3);
        l.0[1].level = 100;
        l.join();
        assert_eq!(l, Lane::new(10.0));
    }

    #[test]
    fn what_stays() {
        let mut e = Edit::new(&info(10.0));
        assert_eq!(e.kept(), [(0.0, 10.0)]);
        assert!([2.0, 4.0, 6.0].into_iter().all(|t| e.picture.split(t)));
        assert_eq!(e.kept(), [(0.0, 10.0)], "a split alone changes nothing");
        e.picture.0[1].level = 0;
        (e.start, e.end) = (1.0, 9.0);
        assert_eq!(e.kept(), [(1.0, 2.0), (4.0, 9.0)]);
        assert_eq!((e.length(), e.skip(0.0), e.skip(1.5), e.skip(3.0), e.skip(9.5)), (6.0, Some(1.0), None, Some(4.0), None));
        e.tracks[0].volume = 50;
        e.tracks[1].on = false;
        e.tracks[0].lane.split(5.0);
        e.tracks[0].lane.0[1].level = 0;
        let heard = e.heard();
        assert_eq!((heard.len(), heard[0].parts[0].level, heard[0].parts[1].level), (1, 50, 0));
    }

    #[test]
    fn crops() {
        let i = info(1.0);
        assert_eq!(Crop::with_shape(&i, 9, 16), Crop { x: 874, y: 0, width: 810, height: 1440 });
        assert_eq!(Crop::with_shape(&i, 21, 9), Crop { x: 0, y: 170, width: 2560, height: 1098 });
    }

    #[test]
    fn fitting_a_size() {
        let i = info(600.0);
        let cut = |seconds: f64, mb: u64, crop| Cut {
            parts: vec![(0.0, seconds)],
            exact: false,
            tracks: vec![Voice { index: 0, name: String::new(), parts: vec![] }],
            mix: false,
            crop,
            limit: Some(mb * 1_000_000),
            export: Export::default(),
        };
        let fit = |s, mb| cut(s, mb, None).fit(&i, "h264", 1.0);
        assert_eq!(fit(5.0, 50).unwrap().height, 1440);
        let f = fit(30.0, 20).unwrap();
        assert!((720..=1080).contains(&f.height) && f.fps == 60.0 && f.kbit < 5333, "{f:?}");
        assert!(fit(60.0, 10).unwrap().fps == 30.0);
        assert!(fit(600.0, 10).is_err());
        assert!(fit(10.0, 500).unwrap().kbit < 60_000, "not larger than it has to be");
        let up = cut(30.0, 20, Some(Crop::with_shape(&i, 9, 16))).fit(&i, "h264", 1.0).unwrap();
        assert!(up.height > up.width && up.width >= 720 && up.width % 2 == 0, "{up:?}");
        // 150 MB in ten minutes
        assert!(cut(60.0, 20, None).fits_as_it_is(&i) && !cut(120.0, 20, None).fits_as_it_is(&i));
        assert!(!cut(60.0, 20, Some(Crop::with_shape(&i, 1, 1))).fits_as_it_is(&i));

        // The same space holds more with a newer format.
        let av1 = cut(60.0, 10, None).fit(&i, "av1", 1.0).unwrap();
        let h264 = fit(60.0, 10).unwrap();
        assert!(av1.height > h264.height || av1.fps > h264.fps, "{av1:?} {h264:?}");
        let mut less = cut(5.0, 50, None);
        (less.export.height, less.export.fps) = (720, 30);
        let f = less.fit(&i, "h264", 1.0).unwrap();
        assert_eq!((f.width, f.height, f.fps), (1280, 720, 30.0));
        assert!(!less.fits_as_it_is(&i));
    }

    #[test]
    fn what_can_stay() {
        let i = info(10.0);
        let cut = |export: Export| Edit::new(&i).cut(false, &export);
        assert!(cut(Export::default()).copies(&i) && cut(Export { height: 1440, fps: 120, ..Default::default() }).copies(&i));
        for e in [
            Export { height: 1080, ..Default::default() },
            Export { fps: 30, ..Default::default() },
            Export { detail: Detail::Balanced, ..Default::default() },
            Export { video: Video::Av1, ..Default::default() },
        ] {
            assert!(!cut(e.clone()).copies(&i), "{e:?}");
        }
        assert!(cut(Export { video: Video::H264, audio: Audio::Opus, ..Default::default() }).copies(&i), "only the sound changes");
        assert_eq!(cut(Export { height: 1080, fps: 30, ..Default::default() }).picture(&i), (1920, 1080, 30.0));
    }
}
