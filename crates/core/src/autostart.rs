//! Starting the service at login, the way all desktops understand.

use std::path::{Path, PathBuf};
use std::{fs, io};

fn file() -> PathBuf {
    crate::settings::config_home().join("autostart/io.github.nykouu.Kinescope.Service.desktop")
}

pub fn is_on() -> bool {
    fs::read_to_string(file()).is_ok_and(|t| !t.lines().any(|l| l == "Hidden=true"))
}

pub fn set(on: bool, service: &Path) -> io::Result<()> {
    let file = file();
    if !on {
        return fs::remove_file(file).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    fs::create_dir_all(file.parent().expect("in a folder"))?;
    fs::write(file, entry(service))
}

fn entry(service: &Path) -> String {
    // Inside the quotes, these four need a backslash, and a backslash itself is doubled once more by the file format.
    let path: String = service.display().to_string().chars().flat_map(|c| if "\"`$\\".contains(c) { vec!['\\', '\\', c] } else { vec![c] }).collect();
    format!("[Desktop Entry]\nType=Application\nName=Kinescope\nComment=Instant Replay and shortcuts\nExec=\"{}\"\nIcon=io.github.nykouu.Kinescope\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n", path.replace('%', "%%"))
}

/// The service that belongs to the running program.
pub fn service() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("kinescope-service")));
    beside.filter(|p| p.is_file()).unwrap_or_else(|| "kinescope-service".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusual_paths_survive() {
        assert!(entry(Path::new("/home/a b/100%/kinescope-service")).contains("Exec=\"/home/a b/100%%/kinescope-service\"\n"));
        assert!(entry(Path::new("/a$b")).contains("Exec=\"/a\\\\$b\"\n"));
    }
}
