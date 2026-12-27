//! Cutting clips: what to keep, and how FFmpeg does it.

use crate::clips::{file, run, strings, Info, Sound, TONES};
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
        Edit { start: 0.0, end: info.seconds, picture: Lane::new(info.seconds), tracks, crop: None, mix: false }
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

    pub fn cut(&self, exact: bool, limit: Option<u64>) -> Cut {
        Cut { parts: self.kept(), exact, tracks: self.heard(), mix: self.mix, crop: self.crop, limit }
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

#[derive(Clone, Debug, PartialEq)]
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

/// How to encode the picture again, the best way first. Each has to be tried, as only that shows whether the graphics card can.
fn encoders(video: &str) -> &'static [&'static [&'static str]] {
    match video {
        // The last one is for Fedora and openSUSE, whose FFmpeg comes without x264.
        "h264" => &[
            &["h264_nvenc", "-preset", "p6", "-rc", "vbr", "-cq", "18", "-b:v", "0"],
            &["libx264", "-preset", "fast", "-crf", "17"],
            &["libopenh264", "-b:v", "40M"],
        ],
        "hevc" => &[
            &["hevc_nvenc", "-preset", "p6", "-rc", "vbr", "-cq", "20", "-b:v", "0"],
            &["libx265", "-preset", "fast", "-crf", "18", "-x265-params", "log-level=error"],
        ],
        "av1" => &[&["av1_nvenc", "-preset", "p6", "-rc", "vbr", "-cq", "24", "-b:v", "0"], &["libsvtav1", "-preset", "7", "-crf", "22"]],
        _ => &[&["libvpx-vp9", "-crf", "22", "-b:v", "0", "-row-mt", "1", "-cpu-used", "4"]],
    }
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

    /// Whether the picture can stay as it is. Then it's done at once, and nothing gets worse.
    pub fn can_copy(&self) -> bool {
        self.parts.len() == 1 && self.crop.is_none()
    }

    /// Whether the limit is no problem even without encoding again
    pub fn fits_as_it_is(&self, info: &Info) -> bool {
        // Only what every browser plays, because that is what the small ones are for.
        let plays = info.video == "h264" && !info.ten_bit;
        let size = info.size as f64 / info.seconds * self.length();
        !self.exact && self.can_copy() && plays && self.limit.is_some_and(|l| info.size > 0 && size < l as f64 * 0.95)
    }

    /// The ways to do it, as FFmpeg's arguments. If one fails, the next may work. `room`: a little less than 1 when the
    /// last try came out larger than the limit.
    pub fn ways(&self, from: &Path, info: &Info, to: &Path, room: f64) -> Result<Vec<Vec<OsString>>, String> {
        if self.parts.is_empty() {
            return Err("Nothing is left of the clip".into());
        }
        if self.limit.is_some() {
            let mut ways = self.small_ways(from, info, to, &self.fit(info, room)?);
            if room == 1.0 && self.fits_as_it_is(info) {
                ways.insert(0, self.arguments(from, info, to, &["copy"], ""));
            }
            return Ok(ways);
        }
        if !self.exact && self.can_copy() {
            return Ok(vec![self.arguments(from, info, to, &["copy"], "")]);
        }
        Ok(encoders(&info.video).iter().map(|e| self.arguments(from, info, to, e, &self.crop_filter())).collect())
    }

    fn crop_filter(&self) -> String {
        self.crop.map(|c| format!("crop={}:{}:{}:{}", c.width, c.height, c.x, c.y)).unwrap_or_default()
    }

    /// How good the picture can be within the limit
    pub fn fit(&self, info: &Info, room: f64) -> Result<Fit, String> {
        let limit = self.limit.ok_or("no limit")? as f64;
        let audio = if self.tracks.is_empty() { 0.0 } else { 128.0 };
        // The container itself needs some space too.
        let video = limit * 8.0 / 1000.0 * 0.96 * room / self.length() - audio;
        if video < 200.0 {
            return Err("This is too long for that size. Keep less of it, or choose a larger size".into());
        }
        let (width, height) = self.crop.map_or((info.width, info.height), |c| (c.width, c.height));
        // The shorter side says how sharp it is, also for upright pictures.
        let side = width.min(height);
        let size = |s: u32| {
            let other = |v: u32| if s == side { v & !1 } else { ((f64::from(v) * f64::from(s) / f64::from(side) / 2.0).round() as u32 * 2).max(2) };
            (other(width), other(height))
        };
        // Enough bits for each pixel, or a smaller picture looks better.
        let pixels = |s: u32, fps: f64| f64::from(size(s).0) * f64::from(size(s).1) * fps;
        let suits = |s: u32, fps: f64| video * 1000.0 / pixels(s, fps) >= 0.04;
        let sides = [side, 1440, 1080, 900, 720, 540, 480, 360].into_iter().filter(|s| *s <= side);
        let fps = info.fps.min(60.0);
        let found = sides.clone().find(|s| *s >= 720.min(side) && suits(*s, fps)).map(|s| (s, fps));
        let found = found.or_else(|| sides.clone().find(|s| suits(*s, fps.min(30.0))).map(|s| (s, fps.min(30.0))));
        let (s, fps) = found.unwrap_or((360.min(side), fps.min(30.0)));
        // More than this makes nothing better, only larger.
        let most = pixels(s, fps) * 0.25 / 1000.0;
        Ok(Fit { width: size(s).0, height: size(s).1, fps, kbit: video.min(most.max(1000.0)) as u32 })
    }

    fn small_ways(&self, from: &Path, info: &Info, to: &Path, fit: &Fit) -> Vec<Vec<OsString>> {
        let rate = |f: f64| format!("{}k", (f64::from(fit.kbit) * f) as u32);
        let (rate, most, buffer) = (rate(1.0), rate(1.4), rate(2.0));
        let crop = self.crop.map(|_| self.crop_filter() + ",").unwrap_or_default();
        let filter = format!("{crop}scale={}:{},fps={}", fit.width, fit.height, fit.fps);
        let encoders: [&[&str]; 3] = [&["h264_nvenc", "-preset", "p6", "-rc", "vbr"], &["libx264", "-preset", "medium"], &["libopenh264"]];
        let one = |e: &[&str], filter: &str| {
            let all = [e, &["-b:v", &rate, "-maxrate", &most, "-bufsize", &buffer, "-pix_fmt", "yuv420p"]].concat();
            self.arguments(from, info, to, &all, filter)
        };
        let mut ways: Vec<_> = encoders.iter().map(|e| one(e, &filter)).collect();
        if info.hdr {
            ways.splice(0..0, encoders.iter().map(|e| one(e, &format!("{filter},{TONES}"))));
        }
        ways
    }

    fn arguments(&self, from: &Path, info: &Info, to: &Path, video: &[&str], filter: &str) -> Vec<OsString> {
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
        let copy_audio = !several && !mixed && !small && self.tracks.iter().all(Voice::is_plain);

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
            let like = info.audio.get(self.tracks[i].index).filter(|_| !small);
            for (option, value) in audio_codec(like, mixed) {
                add(&[&format!("{option}:a:{i}"), value]);
            }
        }
        add(&["-c:v"]);
        add(video);
        if !filter.is_empty() && !several {
            add(&["-vf", filter]);
        }
        if video != ["copy"] && info.ten_bit && !small {
            add(&["-pix_fmt", if video[0].ends_with("nvenc") { "p010le" } else { "yuv420p10le" }]);
        }
        if video != ["copy"] && info.hdr && !small {
            add(&["-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"]);
        }
        // Otherwise some players don't take the file.
        if info.video == "hevc" && !small && !to.extension().is_some_and(|e| e == "mkv" || e == "ts") {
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

/// The same format as before. None: what plays everywhere
fn audio_codec(like: Option<&Sound>, mixed: bool) -> Vec<(&'static str, &'static str)> {
    let Some(s) = like else { return vec![("-c", "aac"), ("-b", "128k"), AAC] };
    let rate = |mix, one| if mixed { mix } else { one };
    match (s.codec.as_str(), s.bits) {
        ("opus", _) => vec![("-c", "libopus"), ("-b", rate("192k", "160k"))],
        ("mp3", _) => vec![("-c", "libmp3lame"), ("-b", "256k")],
        ("ac3", _) => vec![("-c", "ac3"), ("-b", "384k")],
        ("flac", _) => vec![("-c", "flac")],
        ("pcm_s16le", _) => vec![("-c", "pcm_s16le")],
        // FFmpeg 6 says 32 bits in MP4 files without the second one, and then there is only noise.
        ("pcm_s24le", _) => vec![("-c", "pcm_s24le"), ("-bits_per_raw_sample", "24")],
        _ => vec![("-c", "aac"), ("-b", rate("256k", "192k")), AAC],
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
        };
        let fit = |s, mb| cut(s, mb, None).fit(&i, 1.0);
        assert_eq!(fit(5.0, 50).unwrap().height, 1440);
        let f = fit(30.0, 20).unwrap();
        assert!((720..=1080).contains(&f.height) && f.fps == 60.0 && f.kbit < 5333, "{f:?}");
        assert!(fit(60.0, 10).unwrap().fps == 30.0);
        assert!(fit(600.0, 10).is_err());
        assert!(fit(10.0, 500).unwrap().kbit < 60_000, "not larger than it has to be");
        let up = cut(30.0, 20, Some(Crop::with_shape(&i, 9, 16))).fit(&i, 1.0).unwrap();
        assert!(up.height > up.width && up.width >= 720 && up.width % 2 == 0, "{up:?}");
        // 150 MB in ten minutes
        assert!(cut(60.0, 20, None).fits_as_it_is(&i) && !cut(120.0, 20, None).fits_as_it_is(&i));
        assert!(!cut(60.0, 20, Some(Crop::with_shape(&i, 1, 1))).fits_as_it_is(&i));
    }
}
