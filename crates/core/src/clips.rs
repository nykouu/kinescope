//! Finished clips: finding them, looking into them, and cutting them. FFmpeg's programs do the work.

use crate::names;
use crate::settings::{cache_dir, pictures_dir, videos_dir, Settings};
use serde_json::Value;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;
use std::{fs, io};

const EXTENSIONS: [&str; 5] = ["mp4", "mov", "mkv", "webm", "ts"];
const PICTURES: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
/// Marks files that are still being written.
const UNFINISHED: &str = ".kinescope-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Recording,
    Replay,
    /// From the trim editor
    Trimmed,
    Screenshot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub path: PathBuf,
    /// The folder it is in. Empty: none
    pub game: String,
    pub kind: Kind,
    pub time: SystemTime,
    pub size: u64,
}

impl Clip {
    pub fn title(&self) -> String {
        self.path.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ")
    }

    /// Stays the same when the clip moves to another folder.
    pub fn key(&self) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (self.path.file_name(), self.time, self.size).hash(&mut h);
        format!("{:016x}", h.finish())
    }
}

/// The folders, and what they hold.
fn roots(s: &Settings) -> [(PathBuf, Kind); 4] {
    [(s.recordings(), Kind::Recording), (s.replays(), Kind::Replay), (s.trimmed(), Kind::Trimmed), (s.screenshots(), Kind::Screenshot)]
}

/// All clips, the newest first. `recording`: one is being recorded right now, and is left out.
pub fn find(s: &Settings, recording: bool) -> Vec<Clip> {
    let mut clips = search(&roots(s));
    if recording {
        let folder = s.recordings();
        let ours = |c: &&Clip| c.path.parent() == Some(&folder) && c.path.file_name().unwrap_or_default().as_encoded_bytes().starts_with(b"Recording ");
        let newest = clips.iter().filter(ours).max_by_key(|c| &c.path).map(|c| c.path.clone());
        clips.retain(|c| Some(&c.path) != newest.as_ref());
    }
    clips
}

fn search(roots: &[(PathBuf, Kind)]) -> Vec<Clip> {
    let mut clips = Vec::new();
    for (i, (root, kind)) in roots.iter().enumerate() {
        // Several kinds may share a folder. Pictures are told apart by their extension.
        let same = |(other, k): &&(PathBuf, Kind)| other == root && *k != Kind::Screenshot && *kind != Kind::Screenshot;
        if roots[..i].iter().any(|r| same(&r)) {
            continue;
        }
        let guess = roots[i + 1..].iter().any(|r| same(&r));
        clips.extend(files(root, "", *kind, guess));
        for dir in fs::read_dir(root).into_iter().flatten().flatten().filter(|d| d.path().is_dir()) {
            let name = dir.file_name().to_string_lossy().into_owned();
            // One of the folders may be inside another.
            if !name.starts_with('.') && !roots.iter().any(|(r, _)| *r == dir.path()) {
                clips.extend(files(&dir.path(), &name, *kind, guess));
            }
        }
    }
    clips.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.path.cmp(&b.path)));
    clips
}

/// Clips in the folders that earlier versions used, unless somebody chose those.
pub fn left_behind(s: &Settings) -> Vec<Clip> {
    let mut old = Vec::new();
    if s.recordings_folder.is_none() {
        old.push((videos_dir().join("Recordings"), Kind::Recording));
    }
    if s.replays_folder.is_none() {
        old.push((videos_dir().join("Replays"), Kind::Replay));
    }
    if s.screenshots_folder.is_none() {
        old.push((pictures_dir().join("Screenshots"), Kind::Screenshot));
    }
    let used = roots(s);
    old.retain(|(r, _)| !used.iter().any(|(u, _)| u == r));
    let mut clips = search(&old);
    // Other programs save screenshots there too.
    clips.retain(|c| c.kind != Kind::Screenshot || is_our_screenshot(&c.title()));
    for c in &mut clips {
        if c.kind != Kind::Screenshot && trimmed_name(&c.title()) {
            c.kind = Kind::Trimmed;
        }
    }
    clips
}

/// Moves them to where new clips go. Gives how many there were.
pub fn bring_along(s: &Settings) -> io::Result<usize> {
    let clips = left_behind(s);
    for c in &clips {
        move_to_game(s, c, &c.game)?;
        // Only goes when it is empty.
        if let Some(dir) = c.path.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
    for old in [videos_dir().join("Recordings"), videos_dir().join("Replays")] {
        let _ = fs::remove_dir(old);
    }
    Ok(clips.len())
}

/// "Screenshot 2026-12-26 13-00-00"
fn is_our_screenshot(title: &str) -> bool {
    let shape: String = title.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    shape.starts_with("Screenshot 0000-00-00 00-00-00")
}

fn trimmed_name(title: &str) -> bool {
    title.ends_with(" trimmed") || title.rsplit_once(" (").is_some_and(|(t, _)| t.ends_with(" trimmed"))
}

/// With `guess`, the name says what kind it is.
fn files(dir: &Path, game: &str, kind: Kind, guess: bool) -> Vec<Clip> {
    let clip = |e: fs::DirEntry| {
        let path = e.path();
        let extension = path.extension()?.to_str()?.to_lowercase();
        let name = path.file_name()?.to_string_lossy().into_owned();
        let m = fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() > 0)?;
        let wanted: &[&str] = if kind == Kind::Screenshot { &PICTURES } else { &EXTENSIONS };
        if !wanted.contains(&extension.as_str()) || name.starts_with('.') {
            return None;
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let kind = match guess {
            true if trimmed_name(&stem) => Kind::Trimmed,
            true if stem.starts_with("Replay") => Kind::Replay,
            _ => kind,
        };
        Some(Clip { path, game: game.into(), kind, time: m.modified().ok()?, size: m.len() })
    };
    fs::read_dir(dir).into_iter().flatten().flatten().filter_map(clip).collect()
}

/// Moves a clip to a game's folder, or out of all of them with an empty name. Gives its new place.
pub fn move_to_game(s: &Settings, clip: &Clip, game: &str) -> io::Result<PathBuf> {
    let root = match clip.kind {
        Kind::Recording => s.recordings(),
        Kind::Replay => s.replays(),
        Kind::Trimmed => s.trimmed(),
        Kind::Screenshot => s.screenshots(),
    };
    into_folder(&clip.path, &root, game)
}

/// Gives a new file its name and folder, as the settings say. `kind` is a word for people.
pub fn file_away(s: &Settings, file: &Path, kind: &str, game: Option<&str>, time: chrono::DateTime<chrono::Local>) -> io::Result<PathBuf> {
    let mut file = file.to_owned();
    let root = file.parent().unwrap_or(Path::new("")).to_owned();
    // The engine has a name of its own for replays, which looks different from the others.
    let usual = (kind == "Replay").then_some(names::PATTERN);
    if let Some(stem) = s.names.as_deref().or(usual).and_then(|p| names::fill(p, kind, game.unwrap_or_default(), time)) {
        let extension = file.extension().unwrap_or_default().to_string_lossy().into_owned();
        let to = names::free(&root.join(format!("{stem}.{extension}")));
        fs::rename(&file, &to)?;
        file = to;
    }
    match game.filter(|_| s.game_folders) {
        Some(game) => into_folder(&file, &root, game),
        None => Ok(file),
    }
}

/// Moves a file to the game's folder inside `root`.
pub fn into_folder(file: &Path, root: &Path, game: &str) -> io::Result<PathBuf> {
    let dir = crate::games::folder(game).map_or(root.to_owned(), |f| root.join(f));
    if file.parent() == Some(&dir) {
        return Ok(file.to_owned());
    }
    fs::create_dir_all(&dir)?;
    let name = file.file_name().unwrap_or_default();
    let to = names::free(&dir.join(name));
    fs::rename(file, &to)?;
    // The folder it came from goes when it was the last one. This fails otherwise, as it should.
    if let Some(old) = file.parent().filter(|p| *p != root) {
        let _ = fs::remove_dir(old);
    }
    Ok(to)
}

pub fn rename(clip: &Clip, title: &str) -> io::Result<PathBuf> {
    let stem = crate::games::folder(title).ok_or_else(|| io::Error::other("A file can't have that name"))?;
    let to = clip.path.with_file_name(format!("{stem}.{}", clip.path.extension().unwrap_or_default().to_string_lossy()));
    if to == clip.path {
        return Ok(to);
    }
    let to = names::free(&to);
    fs::rename(&clip.path, &to)?;
    Ok(to)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub seconds: f64,
    start: f64,
    pub video: String,
    ten_bit: bool,
    pub hdr: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio: Vec<Sound>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// Empty: it has none
    pub name: String,
    pub codec: String,
    bits: u32,
}

fn run(program: &str, args: &[OsString]) -> Result<Vec<u8>, String> {
    let out = Command::new(program).args(args).env("SVT_LOG", "1").stdin(Stdio::null()).output();
    let out = out.map_err(|e| if e.kind() == io::ErrorKind::NotFound { format!("{program} is missing. It comes with FFmpeg") } else { e.to_string() })?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.lines().last().unwrap_or("FFmpeg failed");
        // Without the name of the file in front
        return Err(why.rsplit(": ").next().unwrap_or(why).to_owned());
    }
    Ok(out.stdout)
}

fn strings(args: &[&str]) -> Vec<OsString> {
    args.iter().map(|a| a.into()).collect()
}

/// FFmpeg takes some names for addresses or options, but never this.
fn file(path: &Path) -> OsString {
    let mut s = OsString::from("file:");
    s.push(path);
    s
}

pub fn info(path: &Path) -> Result<Info, String> {
    let mut args = strings(&["-v", "error", "-show_format", "-show_streams", "-of", "json"]);
    args.push(file(path));
    parse_info(&run("ffprobe", &args)?).ok_or_else(|| "There is no video in this file".into())
}

fn parse_info(json: &[u8]) -> Option<Info> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let streams = v["streams"].as_array()?;
    let kind = |s: &&Value, k: &str| s["codec_type"] == k;
    let number = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok());
    let video = streams.iter().find(|s| kind(s, "video") && s["disposition"]["attached_pic"] != 1)?;
    let fps = video["avg_frame_rate"].as_str().and_then(|r| r.split_once('/')).and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?));
    let sound = |s: &Value| {
        let tag = |k: &str| s["tags"][k].as_str().map(str::trim).filter(|t| !t.is_empty());
        // What writers put there when there is no name
        let handler = tag("handler_name").filter(|h| !["SoundHandler", "Core Media Audio", "Sound Media Handler"].contains(h));
        let bits = s["bits_per_raw_sample"].as_str().and_then(|b| b.parse().ok()).or(s["bits_per_sample"].as_u64().map(|b| b as u32)).unwrap_or(0);
        Sound { name: tag("title").or(handler).unwrap_or_default().into(), codec: s["codec_name"].as_str().unwrap_or_default().into(), bits }
    };
    Some(Info {
        seconds: number(&v["format"]["duration"]).filter(|s| *s > 0.0)?,
        start: number(&v["format"]["start_time"]).unwrap_or_default(),
        video: video["codec_name"].as_str()?.into(),
        ten_bit: video["pix_fmt"].as_str().is_some_and(|p| p.contains("10")),
        hdr: video["color_transfer"] == "smpte2084",
        width: video["width"].as_u64()? as u32,
        height: video["height"].as_u64()? as u32,
        fps: fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(60.0),
        audio: streams.iter().filter(|s| kind(s, "audio")).map(sound).collect(),
    })
}

/// Makes ordinary colors of HDR, which would look pale otherwise. Not every FFmpeg has the filters for it.
const TONES: &str = "zscale=t=linear:npl=200,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p";

/// A picture of a moment, as JPEG.
pub fn frame(path: &Path, at: f64, height: u32, hdr: bool) -> Result<Vec<u8>, String> {
    let scale = format!("scale=-2:{height}");
    if hdr {
        return picture(path, at, &format!("{scale},{TONES}")).or_else(|_| picture(path, at, &scale));
    }
    picture(path, at, &scale)
}

fn picture(path: &Path, at: f64, filter: &str) -> Result<Vec<u8>, String> {
    let mut args = strings(&["-v", "error"]);
    // Pictures have no time.
    if at > 0.0 {
        args.extend(strings(&["-ss", &format!("{at:.3}")]));
    }
    args.push("-i".into());
    args.push(file(path));
    args.extend(strings(&[
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-vf",
        filter,
        "-c:v",
        "mjpeg",
        "-q:v",
        "4",
        "-pix_fmt",
        "yuvj420p",
        "-f",
        "image2pipe",
        "pipe:1",
    ]));
    let picture = run("ffmpeg", &args)?;
    if picture.is_empty() {
        Err("There is no picture there".into())
    } else {
        Ok(picture)
    }
}

/// The small picture for the gallery and the length in seconds. Kept, as both take a moment.
pub fn preview(clip: &Clip) -> Result<(Vec<u8>, f64), String> {
    let (picture, length) = (cache_dir().join(clip.key() + ".jpg"), cache_dir().join(clip.key() + ".length"));
    let kept = || Some((fs::read(&picture).ok()?, fs::read_to_string(&length).ok()?.parse().ok()?));
    if let Some(known) = kept() {
        return Ok(known);
    }
    let (seconds, hdr) = if clip.kind == Kind::Screenshot { (0.0, false) } else { info(&clip.path).map(|i| (i.seconds, i.hdr))? };
    // Not the very beginning, which is often a menu or black.
    let data = frame(&clip.path, seconds * 0.4, 270, hdr).or_else(|_| frame(&clip.path, 0.0, 270, hdr))?;
    let _ = fs::create_dir_all(cache_dir());
    let _ = fs::write(&picture, &data);
    let _ = fs::write(&length, seconds.to_string());
    Ok((data, seconds))
}

/// Removes kept pictures of clips that are gone.
pub fn tidy(clips: &[Clip]) {
    let known: HashSet<String> = clips.iter().map(Clip::key).collect();
    for f in fs::read_dir(cache_dir()).into_iter().flatten().flatten().map(|f| f.path()) {
        let ours = f.extension().is_some_and(|e| e == "jpg" || e == "length");
        if ours && !known.contains(&*f.file_stem().unwrap_or_default().to_string_lossy()) {
            let _ = fs::remove_file(f);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub start: f64,
    pub end: f64,
    /// Exactly there, which means encoding the picture again. Otherwise it starts at the key frame before.
    pub exact: bool,
    /// Which audio tracks, in their new order, with their names
    pub tracks: Vec<(usize, String)>,
    /// All of them in one
    pub mix: bool,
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
        "h264" => &[&["h264_nvenc", "-preset", "p6", "-rc", "vbr", "-cq", "18", "-b:v", "0"], &["libx264", "-preset", "fast", "-crf", "17"]],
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
    pub height: u32,
    pub fps: f64,
    /// For the picture, per second
    pub kbit: u32,
}

impl Cut {
    /// The ways to do it, as FFmpeg's arguments. If one fails, the next may work.
    pub fn ways(&self, from: &Path, info: &Info, to: &Path) -> Vec<Vec<OsString>> {
        if !self.exact && self.limit.is_none() {
            return vec![self.arguments(from, info, to, &["copy"])];
        }
        encoders(&info.video).iter().map(|e| self.arguments(from, info, to, e)).collect()
    }

    /// How good the picture can be within the limit. `room`: a little less than 1 when the last try came out too large.
    pub fn fit(&self, info: &Info, room: f64) -> Result<Fit, String> {
        let limit = self.limit.ok_or("no limit")? as f64;
        let audio = if self.tracks.is_empty() { 0.0 } else { 128.0 };
        // The container itself needs some space too.
        let video = limit * 8.0 / 1000.0 * 0.96 * room / (self.end - self.start) - audio;
        if video < 200.0 {
            return Err("This part is too long for that size. Choose a shorter part or a larger size".into());
        }
        let ratio = f64::from(info.width) / f64::from(info.height);
        // Enough bits for each pixel, or a smaller picture looks better.
        let suits = |h: f64, fps: f64| video * 1000.0 / (h * h * ratio * fps) >= 0.04;
        let heights = [info.height, 1440, 1080, 900, 720, 540, 480, 360].into_iter().filter(|h| *h <= info.height);
        let fps = info.fps.min(60.0);
        let found = heights.clone().find(|h| *h >= 720.min(info.height) && suits((*h).into(), fps)).map(|h| (h, fps));
        let found = found.or_else(|| heights.clone().find(|h| suits((*h).into(), fps.min(30.0))).map(|h| (h, fps.min(30.0))));
        let (height, fps) = found.unwrap_or((360.min(info.height), fps.min(30.0)));
        Ok(Fit { height, fps, kbit: video as u32 })
    }

    /// The ways to stay within the limit.
    pub fn small_ways(&self, from: &Path, info: &Info, to: &Path, fit: &Fit) -> Vec<Vec<OsString>> {
        let rate = |f: f64| format!("{}k", (f64::from(fit.kbit) * f) as u32);
        let (rate, most, buffer) = (rate(1.0), rate(1.4), rate(2.0));
        let filter = format!("scale=-2:{},fps={}", fit.height, fit.fps);
        let encoders: [&[&str]; 2] = [&["h264_nvenc", "-preset", "p6", "-rc", "vbr"], &["libx264", "-preset", "medium"]];
        let one = |e: &[&str], filter: &str| {
            let all = [e, &["-b:v", &rate, "-maxrate", &most, "-bufsize", &buffer, "-vf", filter, "-pix_fmt", "yuv420p"]].concat();
            self.arguments(from, info, to, &all)
        };
        let mut ways: Vec<_> = encoders.iter().map(|e| one(e, &filter)).collect();
        if info.hdr {
            ways.splice(0..0, encoders.iter().map(|e| one(e, &format!("{filter},{TONES}"))));
        }
        ways
    }

    fn arguments(&self, from: &Path, info: &Info, to: &Path, video: &[&str]) -> Vec<OsString> {
        let mut a = strings(&["-v", "error", "-nostdin", "-y", "-progress", "pipe:1", "-ss", &format!("{:.6}", self.start), "-i"]);
        a.push(file(from));
        let mut add = |args: &[&str]| a.extend(strings(args));
        add(&["-t", &format!("{:.6}", self.end - self.start), "-map", "0:v:0"]);
        let small = self.limit.is_some();
        let mixed = (self.mix || small) && self.tracks.len() > 1;
        if mixed {
            let all: String = self.tracks.iter().map(|(i, _)| format!("[0:a:{i}]")).collect();
            add(&[
                "-filter_complex",
                &format!("{all}amix=inputs={}:normalize=0:dropout_transition=0,alimiter=limit=0.97:level=0[mix]", self.tracks.len()),
                "-map",
                "[mix]",
            ]);
            let sound = self.tracks.first().and_then(|(i, _)| info.audio.get(*i));
            add(&sound.filter(|_| !small).map_or(vec!["-c:a", "aac", "-b:a", "128k"], |s| match (s.codec.as_str(), s.bits) {
                ("opus", _) => vec!["-c:a", "libopus", "-b:a", "192k"],
                ("mp3", _) => vec!["-c:a", "libmp3lame", "-b:a", "256k"],
                ("ac3", _) => vec!["-c:a", "ac3", "-b:a", "384k"],
                ("flac", _) => vec!["-c:a", "flac"],
                ("pcm_s16le", _) => vec!["-c:a", "pcm_s16le"],
                // FFmpeg 6 says 32 bits in MP4 files without the second one, and then there is only noise.
                ("pcm_s24le", _) => vec!["-c:a", "pcm_s24le", "-bits_per_raw_sample:a", "24"],
                _ => vec!["-c:a", "aac", "-b:a", "256k"],
            }));
        } else {
            self.tracks.iter().for_each(|(i, _)| add(&["-map", &format!("0:a:{i}")]));
            if small {
                add(&["-c:a", "aac", "-b:a", "128k"]);
            } else {
                // Without the second one, the sound would start at the key frame before, even when the picture doesn't.
                add(&["-c:a", "copy", "-copypriorss:a", "0"]);
            }
        }
        add(&["-c:v"]);
        add(video);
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
        let mix = self.tracks.iter().map(|(_, n)| n.as_str()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" + ");
        let names: Vec<&str> = if mixed { vec![&mix] } else { self.tracks.iter().map(|(_, n)| n.as_str()).collect() };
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

/// Mixes audio tracks into a file of their own, to listen to them before cutting. As FFmpeg's arguments
pub fn listen(from: &Path, tracks: &[usize], to: &Path) -> Vec<OsString> {
    let mut a = strings(&["-v", "error", "-nostdin", "-y", "-i"]);
    a.push(file(from));
    let all: String = tracks.iter().map(|i| format!("[0:a:{i}]")).collect();
    // Filled up at the beginning, so that it starts together with the picture
    let filter =
        format!("{all}amix=inputs={}:normalize=0:dropout_transition=0,alimiter=limit=0.97:level=0,aresample=48000:async=1:first_pts=0[mix]", tracks.len());
    a.extend(strings(&["-filter_complex", &filter, "-map", "[mix]", "-ac", "2", "-c:a", "flac", "-sample_fmt", "s16", "-compression_level", "0"]));
    a.extend(strings(&["-f", "matroska"]));
    a.push(file(to));
    a
}

/// The folder for what is cut out of this clip, with the same game.
pub fn cut_folder(s: &Settings, from: &Path) -> PathBuf {
    let dir = from.parent().unwrap_or(Path::new(""));
    let in_game = roots(s).iter().any(|(r, _)| dir.parent() == Some(r)) && !roots(s).iter().any(|(r, _)| dir == r);
    match dir.file_name().filter(|_| in_game) {
        Some(game) => s.trimmed().join(game),
        None => s.trimmed(),
    }
}

/// Where a cut goes, and the hidden name it has until it is complete.
pub fn cut_names(from: &Path, folder: &Path, small: bool) -> (PathBuf, PathBuf) {
    let stem = from.file_stem().unwrap_or_default().to_string_lossy();
    let stem = stem.strip_suffix(" trimmed").unwrap_or(&stem);
    // The small ones are for sharing, and that works everywhere.
    let extension = if small { "mp4".into() } else { from.extension().unwrap_or_default().to_string_lossy() };
    let to = names::free(&folder.join(format!("{stem} trimmed.{extension}")));
    let hidden = folder.join(format!("{UNFINISHED}{}.{extension}", std::process::id()));
    (to, names::free(&hidden))
}

/// The seconds that are done, from a line of FFmpeg's progress.
pub fn progress(line: &str) -> Option<f64> {
    line.strip_prefix("out_time_us=")?.trim().parse::<f64>().ok().map(|us| us / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_and_moving() {
        let root = std::env::temp_dir().join(format!("kinescope-clips-{}", std::process::id()));
        let s = Settings {
            recordings_folder: Some(root.clone()),
            replays_folder: Some(root.join("Replays")),
            screenshots_folder: Some(root.join("Shots")),
            trimmed_folder: Some(root.join("Cuts")),
            ..Default::default()
        };
        fs::create_dir_all(root.join("Shots")).unwrap();
        fs::write(root.join("Shots/View.png"), "x").unwrap();
        fs::create_dir_all(root.join("Replays/Hades II")).unwrap();
        for f in ["Recording 1.mp4", "Recording 2.mp4", "notes.txt", ".kinescope-1.mp4", "Replays/Replay_3.mkv", "Replays/Hades II/Boss.mp4"] {
            fs::write(root.join(f), "x").unwrap();
        }
        let titles = |recording| {
            let mut all: Vec<_> = find(&s, recording).iter().map(|c| (c.title(), c.game.clone(), c.kind)).collect();
            all.sort_by(|a, b| a.0.cmp(&b.0));
            all
        };
        let clip = |t: &str, g: &str, k| (t.to_owned(), g.to_owned(), k);
        let all = [
            clip("Boss", "Hades II", Kind::Replay),
            clip("Recording 1", "", Kind::Recording),
            clip("Recording 2", "", Kind::Recording),
            clip("Replay 3", "", Kind::Replay),
            clip("View", "", Kind::Screenshot),
        ];
        assert_eq!(titles(false), all);
        assert_eq!(titles(true).len(), 4, "not the one that is being recorded");
        let boss = find(&s, false).into_iter().find(|c| c.title() == "Boss").unwrap();
        assert_eq!(move_to_game(&s, &boss, "").unwrap(), root.join("Replays/Boss.mp4"));
        assert!(!root.join("Replays/Hades II").exists());
        fs::write(root.join("Replays/Other.mp4"), "y").unwrap();
        let boss = Clip { path: root.join("Replays/Boss.mp4"), ..boss };
        assert_eq!(rename(&boss, "Other").unwrap(), root.join("Replays/Other (2).mp4"), "nothing is overwritten");
        assert_eq!(cut_folder(&s, &root.join("Replays/Hades II/Boss.mp4")), s.trimmed().join("Hades II"));
        assert_eq!(cut_folder(&s, &root.join("Recording 1.mp4")), s.trimmed());
        assert_eq!(cut_names(Path::new("/a/B trimmed.mp4"), Path::new("/t"), false).0, Path::new("/t/B trimmed.mp4"));
        // All in one folder: the names say what is what.
        let one = Settings { replays_folder: Some(root.clone()), trimmed_folder: Some(root.clone()), ..s.clone() };
        fs::write(root.join("Replay_9 trimmed.mp4"), "x").unwrap();
        fs::write(root.join("Replay_9.mp4"), "x").unwrap();
        let kinds: Vec<_> = find(&one, false).into_iter().filter(|c| c.title().starts_with("Replay 9")).map(|c| (c.title().len(), c.kind)).collect();
        assert!(kinds.len() == 2 && kinds.contains(&(8, Kind::Replay)) && kinds.contains(&(16, Kind::Trimmed)));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_of_ours() {
        assert!(is_our_screenshot("Screenshot 2026-12-26 13-00-00") && is_our_screenshot("Screenshot 2026-12-26 13-00-00 (2)"));
        assert!(!is_our_screenshot("Screenshot From 2026-12-26 13-00-00") && !is_our_screenshot("Screenshot 20261226 130000"));
        assert!(trimmed_name("A trimmed") && trimmed_name("A trimmed (2)") && !trimmed_name("A trimmed one"));
    }

    #[test]
    fn fitting_a_size() {
        let info = Info { seconds: 600.0, start: 0.0, video: "h264".into(), ten_bit: false, hdr: false, width: 2560, height: 1440, fps: 60.0, audio: vec![] };
        let cut =
            |seconds: f64, mb: u64| Cut { start: 0.0, end: seconds, exact: true, tracks: vec![(0, String::new())], mix: false, limit: Some(mb * 1_000_000) };
        let fit = |s, mb| cut(s, mb).fit(&info, 1.0);
        assert_eq!(fit(5.0, 50).unwrap().height, 1440);
        let f = fit(30.0, 20).unwrap();
        assert!((720..=1080).contains(&f.height) && f.fps == 60.0 && f.kbit < 5333, "{f:?}");
        assert!(fit(60.0, 10).unwrap().fps == 30.0);
        assert!(fit(600.0, 10).is_err());
    }

    #[test]
    fn looking_into_files() {
        let json = br#"{"streams":[{"codec_type":"video","codec_name":"av1","pix_fmt":"yuv420p10le","width":2560,"height":1440,"avg_frame_rate":"60/1"},
            {"codec_type":"audio","codec_name":"pcm_s24le","tags":{"handler_name":"SoundHandler"}},
            {"codec_type":"audio","codec_name":"aac","tags":{"title":"Me","handler_name":"x"}}],"format":{"duration":"12.5","start_time":"0.1"}}"#;
        let i = parse_info(json).unwrap();
        assert_eq!((i.seconds, i.fps, i.ten_bit, i.audio[0].name.as_str(), i.audio[1].name.as_str()), (12.5, 60.0, true, "", "Me"));
        assert_eq!(parse_info(br#"{"streams":[],"format":{"duration":"1"}}"#), None);
        assert_eq!(progress("out_time_us=1500000"), Some(1.5));
        assert_eq!(progress("out_time_us=N/A"), None);
    }
}
