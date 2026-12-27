//! Starting the service at login, the way all desktops understand.

use crate::programs;
use std::path::PathBuf;
use std::{fs, io};

fn file() -> PathBuf {
    const NAME: &str = "autostart/io.github.nykouu.Kinescope.Service.desktop";
    // The Flatpak's own folder is not where the desktop looks.
    if programs::is_flatpak() {
        return crate::settings::home().join(".config").join(NAME);
    }
    crate::settings::config_home().join(NAME)
}

pub fn is_on() -> bool {
    fs::read_to_string(file()).is_ok_and(|t| !t.lines().any(|l| l == "Hidden=true"))
}

pub fn set(on: bool) -> io::Result<()> {
    let file = file();
    if !on {
        return fs::remove_file(file).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    fs::create_dir_all(file.parent().expect("in a folder"))?;
    fs::write(file, entry(&programs::line("kinescope-service")))
}

fn entry(command: &[String]) -> String {
    // Inside the quotes, these four need a backslash, and a backslash itself is doubled once more by the file format.
    let quoted = |a: &String| {
        let a: String = a.chars().flat_map(|c| if "\"`$\\".contains(c) { vec!['\\', '\\', c] } else { vec![c] }).collect();
        format!("\"{}\"", a.replace('%', "%%"))
    };
    let line = command.iter().map(quoted).collect::<Vec<_>>().join(" ");
    format!("[Desktop Entry]\nType=Application\nName=Kinescope\nComment=Instant Replay and shortcuts\nExec={line}\nIcon=io.github.nykouu.Kinescope\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_words() {
        assert!(entry(&["/a b.AppImage".into(), "kinescope-service".into()]).contains("Exec=\"/a b.AppImage\" \"kinescope-service\"\n"));
    }

    #[test]
    fn unusual_paths_survive() {
        assert!(entry(&["/home/a b/100%/kinescope-service".into()]).contains("Exec=\"/home/a b/100%%/kinescope-service\"\n"));
        assert!(entry(&["/a$b".into()]).contains("Exec=\"/a\\\\$b\"\n"));
    }
}
