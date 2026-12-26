//! File names for recordings.

use chrono::{DateTime, Local};
use std::path::{Path, PathBuf};

/// A path in `dir` that isn't taken yet: "Recording 2026-12-26 11-20-05.mp4".
pub fn recording(dir: &Path, now: DateTime<Local>, extension: &str) -> PathBuf {
    free(&dir.join(format!("Recording {}.{extension}", now.format("%Y-%m-%d %H-%M-%S"))))
}

pub fn screenshot(dir: &Path, now: DateTime<Local>, extension: &str) -> PathBuf {
    free(&dir.join(format!("Screenshot {}.{extension}", now.format("%Y-%m-%d %H-%M-%S"))))
}

/// This path, or one with a number if something is there already.
pub fn free(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let numbered = (2..).map(|n| path.with_file_name(format!("{stem} ({n}){extension}")));
    std::iter::once(path.to_owned()).chain(numbered).find(|p| !p.exists()).expect("some number is free")
}

/// A path as part of a file:// address
pub fn percent(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"/-._~".contains(b);
    path.as_os_str().as_bytes().iter().map(|b| if plain(b) { (*b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(percent(Path::new("/v/Vídeo 1.mp4")), "/v/V%C3%ADdeo%201.mp4");
    }

    use chrono::TimeZone;

    #[test]
    fn never_overwrites() {
        let dir = std::env::temp_dir().join(format!("kinescope-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = Local.with_ymd_and_hms(2026, 12, 26, 11, 20, 5).unwrap();
        let first = recording(&dir, now, "mp4");
        assert_eq!(first, dir.join("Recording 2026-12-26 11-20-05.mp4"));
        std::fs::write(&first, "").unwrap();
        assert_eq!(recording(&dir, now, "mp4"), dir.join("Recording 2026-12-26 11-20-05 (2).mp4"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
