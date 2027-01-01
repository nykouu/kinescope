//! Brings files back from the desktop's trash. Putting them there is up to GTK.
//!
//! <https://specifications.freedesktop.org/trash-spec/latest/>

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

/// Brings back what was at this path. If there were several, the one that was deleted last.
pub fn restore(path: &Path) -> io::Result<()> {
    if path.symlink_metadata().is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "there is another file with that name now"));
    }
    let (info, file) = find(path).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "it isn’t in the trash any more"))?;
    // An empty folder of a game may be gone.
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    if let Err(e) = fs::rename(&file, path) {
        if e.kind() != io::ErrorKind::CrossesDevices {
            return Err(e);
        }
        let copied = fs::copy(&file, path).and_then(|_| fs::File::options().write(true).open(path)?.set_modified(file.metadata()?.modified()?));
        if let Err(e) = copied {
            let _ = fs::remove_file(path);
            return Err(e);
        }
        fs::remove_file(&file)?;
    }
    let _ = fs::remove_file(info);
    Ok(())
}

/// Where trash can be, with the folder that paths in it start from
fn places(path: &Path) -> Vec<(PathBuf, PathBuf)> {
    let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    // Inside a Flatpak the first is its own, but the trash is that of the desktop.
    let home = env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"));
    let mut all: Vec<_> = data.into_iter().chain(home).map(|d| (d.join("Trash"), PathBuf::from("/"))).collect();
    if let Ok(me) = fs::metadata("/proc/self") {
        // Other drives have their own.
        for top in path.ancestors().skip(1) {
            all.push((top.join(".Trash").join(me.uid().to_string()), top.into()));
            all.push((top.join(format!(".Trash-{}", me.uid())), top.into()));
        }
    }
    all
}

fn find(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    for (trash, top) in places(path) {
        for info in fs::read_dir(trash.join("info")).into_iter().flatten().flatten().map(|e| e.path()) {
            let Some(name) = info.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".trashinfo")) else { continue };
            let Ok(text) = fs::read_to_string(&info) else { continue };
            let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
            let file = trash.join("files").join(name);
            if value("Path").is_some_and(|p| top.join(plain(p)) == path) && file.is_file() {
                let time = info.metadata().and_then(|m| m.modified()).ok();
                found.push((value("DeletionDate").unwrap_or_default().to_owned(), time, info, file));
            }
        }
    }
    found.into_iter().max().map(|(_, _, info, file)| (info, file))
}

/// Without the %20 of addresses
fn plain(text: &str) -> PathBuf {
    let (text, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < text.len() {
        let code = (text[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten();
        match code.and_then(|c| std::str::from_utf8(c).ok()).and_then(|c| u8::from_str_radix(c, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(text[i]);
                i += 1;
            }
        }
    }
    OsString::from_vec(out).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back() {
        let top = env::temp_dir().join(format!("kinescope-trash-{}", std::process::id()));
        let trash = top.join(format!(".Trash-{}", fs::metadata("/proc/self").unwrap().uid()));
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::create_dir_all(trash.join("files")).unwrap();
        let put = |name: &str, path: &str, date: &str| {
            fs::write(trash.join("files").join(name), name).unwrap();
            fs::write(trash.join("info").join(format!("{name}.trashinfo")), format!("[Trash Info]\nPath={path}\nDeletionDate={date}\n")).unwrap();
        };
        put("a.mp4", "Hades%20II/100%25%20%C3%A9.mp4", "2027-01-01T10:00:00");
        put("a.2.mp4", "Hades%20II/100%25%20%C3%A9.mp4", "2027-01-01T11:00:00");
        put("b.mp4", "Hades%20II/b.mp4", "2027-01-01T12:00:00");
        let path = top.join("Hades II/100% é.mp4");
        restore(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "a.2.mp4", "the last one");
        assert!(!trash.join("info/a.2.mp4.trashinfo").exists());
        assert_eq!(restore(&path).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        fs::remove_file(&path).unwrap();
        restore(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "a.mp4");
        fs::remove_file(&path).unwrap();
        assert_eq!(restore(&path).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(trash.join("files/b.mp4").exists());
        fs::remove_dir_all(top).unwrap();
    }
}
