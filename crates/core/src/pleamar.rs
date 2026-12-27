//! The keys of the pleamar-wm desktop, which are lines in a file.

use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq)]
pub struct Keys {
    /// Which of our commands runs with which keys: {"save": "Super+F10"}
    pub commands: BTreeMap<String, String>,
    /// The lines about shortcuts that apps set up
    pub shortcuts: Vec<String>,
}

pub fn keys_file() -> Option<PathBuf> {
    let set = |name| env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let folder = set("PLEAMAR_CONFIG").or_else(|| Some(set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?.join("pleamar")))?;
    Some(folder.join("keys.conf"))
}

pub fn read(text: &str) -> Keys {
    let mut binds: Vec<(String, Option<&'static str>)> = Vec::new();
    let mut shortcuts = Vec::new();
    for line in text.lines().map(str::trim) {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("shortcut"), _) => shortcuts.push(line.split_whitespace().collect::<Vec<_>>().join(" ")),
            (Some(what @ ("bind" | "unbind")), Some(keys)) => {
                // Keys have one meaning: that of the last line.
                binds.retain(|(k, _)| !same(k, keys));
                if what == "bind" {
                    binds.push((tidy(keys), command(line)));
                }
            }
            _ => {}
        }
    }
    // Of several keys for the same, the last ones
    Keys { commands: binds.into_iter().filter_map(|(keys, id)| Some((id?.to_owned(), keys))).collect(), shortcuts }
}

/// What the line does, if it runs one of our commands as they are on the Shortcuts page
fn command(line: &str) -> Option<&'static str> {
    let (_, run) = line.split_once(" launch ")?;
    let run = run.split(" #").next()?;
    let mut words = run.split_whitespace().map(|w| w.trim_matches(['"', '\'']));
    let ours = words.by_ref().find_map(|w| ["kinescope-cli", "kinescope-overlay"].into_iter().find(|p| w.ends_with(p)))?;
    if ours == "kinescope-overlay" {
        return Some("overlay");
    }
    let mut rest = words.skip_while(|w| w.starts_with("io.github."));
    let id = rest.next()?;
    // Such as "save 30", which is something else
    let more = rest.next().is_some();
    ["overlay", "record", "pause", "save", "screenshot", "mic"].into_iter().find(|i| *i == id && !more)
}

fn same(a: &str, b: &str) -> bool {
    let parts = |k: &str| {
        let mut p: Vec<_> = k.split('+').map(str::to_lowercase).collect();
        p.sort();
        p
    };
    parts(a) == parts(b)
}

/// "alt+f10" as people write it: "Alt+F10"
pub fn tidy(keys: &str) -> String {
    let big = |p: &str| p.chars().next().map(|c| c.to_uppercase().chain(p.chars().skip(1)).collect::<String>()).unwrap_or_default();
    keys.split('+').map(big).collect::<Vec<_>>().join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_our_commands() {
        let keys = read(
            "defaults\n# bind Super+a launch kinescope-cli mic\nbind Super+F10            launch /home/me/.local/bin/kinescope-cli save  # flamingo-custom: Clip that\n\
             bind super+z launch 'kinescope-overlay'\nbind Super+F9 repeat locked launch flatpak run --command=kinescope-cli io.github.nykouu.Kinescope record\n\
             bind Super+s launch kinescope-cli save 30\nbind Super+q close\nbind Super+p launch kinescope-cli pause\nbind Super+P launch kitty\n\
             bind Super+m launch kinescope-cli mic\nunbind Super+m\nshortcut   screenshot Super+F7\n",
        );
        let commands = [("overlay", "Super+Z"), ("record", "Super+F9"), ("save", "Super+F10")].map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(keys, Keys { commands: commands.into(), shortcuts: vec!["shortcut screenshot Super+F7".into()] });
    }

    #[test]
    fn writes_keys_nicely() {
        assert_eq!(tidy("Alt+f10"), "Alt+F10");
        assert_eq!(tidy("Ctrl+Shift+z"), "Ctrl+Shift+Z");
        assert_eq!(tidy(""), "");
    }
}
