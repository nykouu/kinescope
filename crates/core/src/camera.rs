//! The webcam. One program reads it and shares its pictures, because a camera can only be opened once, but several engines may
//! want it at the same time.

use crate::settings::runtime_dir;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub on: bool,
    /// Left out for now. Unlike `on`, this works at any moment.
    pub hidden: bool,
    /// Its name in /dev/v4l/by-id, or its path. Unset: the first one
    pub device: Option<String>,
    pub in_recordings: bool,
    /// Off at first, as the camera would never rest.
    pub in_replays: bool,
    pub in_streams: bool,
    /// Only the person, without what is behind
    pub cut_out: bool,
    pub mirror: bool,
    /// Height, in percent of the video's
    pub size: u32,
    /// Place, in thousandths of the free space. 0, 0 is the upper left corner.
    pub x: u32,
    pub y: u32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            on: false,
            hidden: false,
            device: None,
            in_recordings: true,
            in_replays: false,
            in_streams: true,
            cut_out: false,
            mirror: false,
            size: 30,
            x: 1000,
            y: 1000,
        }
    }
}

impl Camera {
    pub fn checked(mut self) -> Self {
        self.size = self.size.clamp(10, 100);
        self.x = self.x.min(1000);
        self.y = self.y.min(1000);
        self
    }
}

/// A camera, and the picture to ask it for
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub mjpeg: bool,
}

/// The cameras that are there. The engine knows what they can do.
pub fn devices(engine: &Path) -> Vec<Device> {
    let Ok(out) = Command::new(engine).arg("--list-v4l2-devices").stdin(Stdio::null()).stderr(Stdio::null()).output() else { return Vec::new() };
    let mut all = parse(&String::from_utf8_lossy(&out.stdout));
    let links: Vec<(String, PathBuf)> = fs::read_dir("/dev/v4l/by-id")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, fs::canonicalize(e.path()).ok()?)))
        .collect();
    for d in &mut all {
        if let Some((name, _)) = links.iter().find(|(_, p)| *p == d.path) {
            d.id = name.clone();
        }
        let about = d.path.file_name().map(|n| Path::new("/sys/class/video4linux").join(n).join("name"));
        if let Some(name) = about.and_then(|p| fs::read_to_string(p).ok()).map(|n| nice(&n)).filter(|n| !n.is_empty()) {
            d.name = name;
        }
    }
    all
}

/// The one that is chosen
pub fn device(all: &[Device], chosen: Option<&str>) -> Option<Device> {
    match chosen {
        Some(id) => all.iter().find(|d| d.id == id),
        None => all.first(),
    }
    .cloned()
}

/// Many say their name twice: "HD Webcam C920: HD Webcam C920"
fn nice(name: &str) -> String {
    let name = name.trim();
    match name.split_once(": ") {
        Some((a, b)) if a.starts_with(b) || b.starts_with(a) => a.into(),
        _ => name.into(),
    }
}

/// Lines such as "/dev/video0|1280x720@30hz|mjpeg"
fn parse(text: &str) -> Vec<Device> {
    let mut all: Vec<Device> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('|');
        let (Some(path), Some(mode), Some(kind)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Some((size, fps)) = mode.split_once('@') else { continue };
        let Some((w, h)) = size.split_once('x') else { continue };
        let (Ok(width), Ok(height), Ok(fps)) = (w.parse(), h.parse(), fps.trim_end_matches("hz").parse()) else { continue };
        let new = Device { id: path.into(), name: path.into(), path: path.into(), width, height, fps, mjpeg: kind.trim() == "mjpeg" };
        match all.iter_mut().find(|d| d.path == new.path) {
            Some(d) if worth(&new) > worth(d) => *d = new,
            Some(_) => {}
            None => all.push(new),
        }
    }
    all
}

/// Large enough for a part of the video, smooth, and wide, as what finds the person expects that.
fn worth(d: &Device) -> (bool, std::cmp::Reverse<u32>, bool, std::cmp::Reverse<u32>, bool) {
    use std::cmp::Reverse;
    (d.fps >= 24 && d.height <= 1080, Reverse(d.height.abs_diff(720)), d.width * 9 == d.height * 16, Reverse(d.fps.abs_diff(30)), d.mjpeg)
}

/// Whether this engine can put the pictures into the video.
pub fn has_frames(engine: &Path) -> bool {
    crate::engine::ask(engine, "--help").is_some_and(|t| t.contains("frames:<file>"))
}

/// Where the pictures are while the camera is in use
pub fn frames_path() -> PathBuf {
    runtime_dir().join("camera.frames")
}

const MAGIC: u32 = 0x4d41_434b;
const SLOTS: u32 = 3;
const DATA: u64 = 4096;

/// Where to draw a picture, and how large. The same numbers as in the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub size: u32,
    pub x: u32,
    pub y: u32,
}

/// The file with the pictures. The engine's `frames.h` describes it.
pub struct Writer {
    file: File,
    path: PathBuf,
    bytes: u64,
    slot: u32,
    sequence: u32,
}

impl Writer {
    pub fn new(path: &Path, width: u32, height: u32) -> io::Result<Writer> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Under another name until it is ready. Nobody else may read what the camera sees.
        let new = path.with_extension("new");
        let _ = fs::remove_file(&new);
        let file = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&new)?;
        let bytes = u64::from(width) * u64::from(height) * 4;
        file.set_len(DATA + bytes * u64::from(SLOTS))?;
        file.write_all_at(&[MAGIC, 1, width, height].map(u32::to_ne_bytes).concat(), 0)?;
        fs::rename(&new, path)?;
        Ok(Writer { file, path: path.into(), bytes, slot: 0, sequence: 0 })
    }

    /// `now`: in milliseconds of the monotonic clock
    pub fn write(&mut self, picture: &[u8], place: Place, now: u64) -> io::Result<()> {
        assert_eq!(picture.len() as u64, self.bytes, "a whole picture");
        self.slot = (self.slot + 1) % SLOTS;
        self.sequence = self.sequence.checked_add(1).unwrap_or(1);
        self.file.write_all_at(picture, DATA + self.bytes * u64::from(self.slot))?;
        self.file.write_all_at(&now.to_ne_bytes(), 40)?;
        self.file.write_all_at(&[place.size * 10, place.x, place.y].map(u32::to_ne_bytes).concat(), 24)?;
        // Last, as this says that there is something new
        self.file.write_all_at(&[self.slot, self.sequence].map(u32::to_ne_bytes).concat(), 16)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Default)]
pub struct Reader {
    file: Option<File>,
    sequence: u32,
}

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// RGBA
    pub data: Vec<u8>,
}

impl Reader {
    /// The newest picture, if there is one that hasn't been read yet
    pub fn next(&mut self, path: &Path) -> Option<Picture> {
        use std::os::unix::fs::MetadataExt;
        let there = fs::metadata(path).ok().map(|m| m.ino());
        if self.file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.ino()) != there {
            *self = Reader { file: File::open(path).ok(), sequence: 0 };
        }
        let file = self.file.as_ref()?;
        let mut head = [0; 24];
        file.read_exact_at(&mut head, 0).ok()?;
        let n = |i: usize| u32::from_ne_bytes(head[i * 4..][..4].try_into().expect("four bytes"));
        let (width, height, slot, sequence) = (n(2), n(3), n(4), n(5));
        if n(0) != MAGIC || width > 8192 || height > 8192 || sequence == self.sequence {
            return None;
        }
        let bytes = width as usize * height as usize * 4;
        let mut data = vec![0; bytes];
        file.read_exact_at(&mut data, DATA + bytes as u64 * u64::from(slot % SLOTS)).ok()?;
        self.sequence = sequence;
        Some(Picture { width, height, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_good_picture() {
        let all = parse(
            "/dev/video0|1920x1080@30hz|mjpeg\n/dev/video0|1280x720@60hz|mjpeg\n/dev/video0|1280x720@30hz|mjpeg\n/dev/video0|1280x720@10hz|yuyv\n\
             /dev/video0|960x720@30hz|mjpeg\nnonsense\n/dev/video2|640x480@30hz|yuyv\n/dev/video2|640x360@30hz|yuyv\n",
        );
        let short = |d: &Device| (d.path.display().to_string(), d.width, d.height, d.fps, d.mjpeg);
        assert_eq!(all.iter().map(short).collect::<Vec<_>>(), [("/dev/video0".into(), 1280, 720, 30, true), ("/dev/video2".into(), 640, 480, 30, false)]);
        assert_eq!(device(&all, None).unwrap().path, Path::new("/dev/video0"));
        assert_eq!(device(&all, Some("/dev/video2")).unwrap().width, 640);
        assert!(device(&all, Some("usb-gone")).is_none(), "another camera might show what nobody expects");
        assert_eq!(nice("HD Webcam C920: HD Webcam C920\n"), "HD Webcam C920");
        assert_eq!(nice("Integrated Camera: Integrated C"), "Integrated Camera");
    }

    #[test]
    fn shares_pictures() {
        let dir = std::env::temp_dir().join(format!("kinescope-frames-{}", std::process::id()));
        let path = dir.join("camera.frames");
        let mut r = Reader::default();
        assert!(r.next(&path).is_none());
        let mut w = Writer::new(&path, 2, 1).unwrap();
        assert!(r.next(&path).is_none(), "nothing was written yet");
        let place = Place { size: 30, x: 1000, y: 0 };
        w.write(&[1, 2, 3, 4, 5, 6, 7, 8], place, 77).unwrap();
        let p = r.next(&path).unwrap();
        assert_eq!((p.width, p.height, p.data), (2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(r.next(&path).is_none(), "only once");
        let raw = fs::read(&path).unwrap();
        let n = |at: usize| u32::from_ne_bytes(raw[at..at + 4].try_into().unwrap());
        assert_eq!([n(16), n(20), n(24), n(28), n(32), n(40)], [1, 1, 300, 1000, 0, 77]);
        drop(w);
        assert!(!path.exists() && r.next(&path).is_none());
        // Another camera, with other pictures
        let mut w = Writer::new(&path, 1, 1).unwrap();
        w.write(&[9; 4], place, 78).unwrap();
        assert_eq!(r.next(&path).unwrap().data, [9; 4]);
        drop(w);
        fs::remove_dir_all(dir).unwrap();
    }
}
