//! Where Kinescope's own programs are, and how to start them. Inside a Flatpak or an AppImage that isn't as simple as a path.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const ID: &str = "io.github.nykouu.Kinescope";

pub fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// The AppImage this runs from. Its files are only there while its first program runs, so everything that should outlive
/// that has to be started through it.
pub fn appimage() -> Option<PathBuf> {
    // Another AppImage may have started this, and passed on its own.
    let folder = env::var_os("APPDIR").map(PathBuf::from)?;
    folder.join("bin/kinescope").exists().then(|| env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()))?
}

/// The program next to the running one
fn beside(name: &str) -> PathBuf {
    let path = env::current_exe().ok().and_then(|p| Some(p.parent()?.join(name)));
    path.filter(|p| p.is_file()).unwrap_or_else(|| name.into())
}

/// Starts one of Kinescope's programs.
pub fn command(name: &str) -> Command {
    match appimage() {
        Some(image) => {
            let mut c = Command::new(image);
            c.arg(name);
            c
        }
        None => Command::new(beside(name)),
    }
}

/// What to write down for somebody else to start it later, such as the desktop.
pub fn line(name: &str) -> Vec<String> {
    if is_flatpak() {
        return vec!["flatpak".into(), "run".into(), format!("--command={name}"), ID.into()];
    }
    match appimage() {
        Some(image) => vec![image.display().to_string(), name.into()],
        None => vec![beside(name).display().to_string()],
    }
}

/// The same for a terminal
pub fn shown(name: &str) -> String {
    let plain = |s: &String| s.chars().all(|c| c.is_alphanumeric() || "/._-=:+".contains(c));
    line(name).iter().map(|a| if plain(a) { a.clone() } else { format!("'{}'", a.replace('\'', r"'\''")) }).collect::<Vec<_>>().join(" ")
}

/// A program of the system, which a Flatpak has to ask for.
pub fn system(name: impl AsRef<OsStr>) -> Command {
    if !is_flatpak() {
        return Command::new(name);
    }
    let mut c = Command::new("flatpak-spawn");
    c.args(["--host", "--watch-bus"]).arg(name);
    c
}

/// Whether the engine can record a display by its name, or an area. On Wayland a helper with special rights does that, which
/// the system can't start from inside a Flatpak or an AppImage.
pub fn can_name_displays() -> bool {
    !(env::var_os("WAYLAND_DISPLAY").is_some() && (is_flatpak() || appimage().is_some()))
}

/// Something about every process, from its file in /proc: comm, stat, …
pub fn processes(file: &str) -> Vec<(u64, Vec<u8>)> {
    if is_flatpak() {
        // The system's are only visible from outside. Empty lines can be left out, there are none of interest.
        let script = format!("exec grep -asH '' /proc/[0-9]*/{file}");
        let Ok(out) = system("sh").args(["-c", &script]).output() else { return Vec::new() };
        return numbered(&out.stdout, b'\n', file);
    }
    let pid = |e: &fs::DirEntry| e.file_name().to_str()?.parse().ok();
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    entries.filter_map(|e| Some((pid(&e)?, fs::read(e.path().join(file)).ok()?))).collect()
}

/// The environment of every process of this user that has one of these variables in it
pub fn environments(variables: &[&str]) -> Vec<(u64, Vec<u8>)> {
    if !is_flatpak() {
        // Those of other users can't be read.
        return processes("environ");
    }
    let script = format!("exec grep -azsHE '^({})=' /proc/[0-9]*/environ", variables.join("|"));
    let Ok(out) = system("sh").args(["-c", &script]).output() else { return Vec::new() };
    numbered(&out.stdout, 0, "environ")
}

/// Puts together what grep found: "/proc/12/comm:text", with several for one process.
fn numbered(found: &[u8], end: u8, file: &str) -> Vec<(u64, Vec<u8>)> {
    let mut all: Vec<(u64, Vec<u8>)> = Vec::new();
    for line in found.split(|b| *b == end) {
        let Some(colon) = line.iter().position(|b| *b == b':') else { continue };
        let name = String::from_utf8_lossy(&line[..colon]);
        let Some(pid) = name.strip_prefix("/proc/").and_then(|n| n.strip_suffix(file)?.strip_suffix('/')?.parse().ok()) else { continue };
        if all.last().is_none_or(|l| l.0 != pid) {
            all.push((pid, Vec::new()));
        }
        let text = &mut all.last_mut().expect("just added").1;
        text.extend(&line[colon + 1..]);
        text.push(end);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_grep_finds() {
        let found = b"/proc/7/environ:SteamAppId=1\0/proc/7/environ:GAME_NAME=a:b\0/proc/8/environ:SteamAppId=2\0";
        let all = numbered(found, 0, "environ");
        assert_eq!(all, [(7, b"SteamAppId=1\0GAME_NAME=a:b\0".to_vec()), (8, b"SteamAppId=2\0".to_vec())]);
        assert_eq!(numbered(b"/proc/7/comm:obs\n", b'\n', "comm"), [(7, b"obs\n".to_vec())]);
        assert!(numbered(b"nonsense\n", b'\n', "comm").is_empty());
    }

    #[test]
    fn finds_itself() {
        let me = u64::from(std::process::id());
        assert!(processes("comm").iter().any(|(pid, _)| *pid == me));
    }
}
