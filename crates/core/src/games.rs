//! Finds out which game is running, from what Steam, Lutris and Heroic tell the games they start.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The game that was started last, if one is running.
pub fn running() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let me = fs::metadata("/proc/self").ok()?.uid();
    // When the first process of each game started: helpers may start much later.
    let mut games: HashMap<Hint, u64> = HashMap::new();
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let dir = entry.path();
        if !entry.file_name().as_encoded_bytes()[0].is_ascii_digit() || entry.metadata().map(|m| m.uid()).ok() != Some(me) {
            continue;
        }
        let Some(hint) = fs::read(dir.join("environ")).ok().and_then(|e| hint(&e)) else { continue };
        let start = fs::read_to_string(dir.join("stat")).ok().and_then(|s| started(&s)).unwrap_or_default();
        let first = games.entry(hint).or_insert(start);
        *first = start.min(*first);
    }
    let mut games: Vec<_> = games.into_iter().collect();
    games.sort_by_key(|(_, start)| std::cmp::Reverse(*start));
    games.into_iter().find_map(|(hint, _)| hint.name())
}

#[derive(Debug, PartialEq, Eq, Hash)]
enum Hint {
    Steam(u64),
    Name(String),
}

impl Hint {
    fn name(self) -> Option<String> {
        match self {
            Hint::Name(name) => Some(name),
            Hint::Steam(id) => steam_folders().iter().find_map(|s| steam_name(s, id)),
        }
    }
}

fn hint(environment: &[u8]) -> Option<Hint> {
    let get = |key: &str| {
        let value = environment.split(|b| *b == 0).find_map(|line| line.strip_prefix(key.as_bytes())?.strip_prefix(b"="))?;
        Some(String::from_utf8_lossy(value).trim().to_owned()).filter(|v| !v.is_empty())
    };
    let steam = get("SteamGameId").or_else(|| get("SteamAppId")).and_then(|v| v.parse().ok());
    // 0 is Steam itself, the other one SteamVR.
    if let Some(id) = steam.filter(|id| ![0, 250820].contains(id)) {
        return Some(Hint::Steam(id));
    }
    // GAME_NAME alone could be anybody's.
    get("LUTRIS_GAME_UUID").and_then(|_| get("GAME_NAME")).or_else(|| get("HEROIC_GAME_TITLE")).map(Hint::Name)
}

/// The start time in /proc/…/stat. The program's name before it may hold spaces and brackets.
fn started(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

fn steam_folders() -> Vec<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"].iter().map(|p| home.join(p)).filter(|p| p.is_dir()).collect()
}

fn steam_name(steam: &Path, id: u64) -> Option<String> {
    if id > u32::MAX.into() {
        // Something the user added to Steam. The upper half is its number.
        let mut lists = fs::read_dir(steam.join("userdata")).ok()?.flatten().map(|d| d.path().join("config/shortcuts.vdf"));
        return lists.find_map(|f| shortcut_name(&fs::read(f).ok()?, (id >> 32) as u32));
    }
    libraries(steam).iter().find_map(|l| values(&fs::read_to_string(l.join(format!("steamapps/appmanifest_{id}.acf"))).ok()?, "name").next())
}

/// The values of all lines like: "key"  "value"
fn values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(move |l| {
        let rest = l.trim().strip_prefix('"')?.strip_prefix(key)?.strip_prefix('"')?.trim().strip_prefix('"')?;
        Some(rest.strip_suffix('"')?.replace("\\\"", "\"").replace("\\\\", "\\"))
    })
}

/// In Steam's binary list of added programs, each has its number and then its name.
fn shortcut_name(list: &[u8], id: u32) -> Option<String> {
    let find = |in_: &[u8], what: &[u8]| in_.windows(what.len()).position(|w| w.eq_ignore_ascii_case(what)).map(|i| i + what.len());
    let mut number = b"\x02appid\0".to_vec();
    number.extend(id.to_le_bytes());
    let rest = &list[find(list, &number)?..];
    let name = &rest[find(rest, b"\x01appname\0")?..];
    Some(String::from_utf8_lossy(name.split(|b| *b == 0).next()?).into_owned()).filter(|n| !n.is_empty())
}

/// The names of all games that Steam has installed.
pub fn installed() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for library in steam_folders().iter().flat_map(|s| libraries(s)) {
        for f in fs::read_dir(library.join("steamapps")).into_iter().flatten().flatten().map(|f| f.path()) {
            let app = f.file_name().unwrap_or_default().to_string_lossy().starts_with("appmanifest_");
            let name = app.then(|| values(&fs::read_to_string(&f).ok()?, "name").next()).flatten();
            // Tools that come with Steam
            names.extend(name.filter(|n| !["Proton", "Steam Linux Runtime", "Steamworks Common"].iter().any(|t| n.starts_with(t))));
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

fn libraries(steam: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
    std::iter::once(steam.to_owned()).chain(values(&text, "path").map(PathBuf::from)).collect()
}

/// The folder for a game's clips. The name works on Windows drives too.
pub fn folder(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control()).map(|c| if "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut name = name.trim_matches(['.', ' ']);
    while name.len() > 120 {
        name = &name[..name.char_indices().next_back()?.0];
    }
    (!name.is_empty()).then(|| name.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_launchers_say() {
        assert_eq!(hint(b"A=1\0SteamAppId=1145350\0SteamGameId=1145350\0"), Some(Hint::Steam(1145350)));
        assert_eq!(hint(b"SteamAppId=0\0"), None);
        assert_eq!(hint(b"NotSteamAppId=5\0GAME_NAME=x\0"), None);
        assert_eq!(hint(b"LUTRIS_GAME_UUID=1\0GAME_NAME=Osu!\0"), Some(Hint::Name("Osu!".into())));
        assert_eq!(started("12 (a) b) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 777 20"), Some(777));
    }

    #[test]
    fn steam_files() {
        let text = "\"0\"\n{\n\t\"path\"\t\t\"/mnt/games\"\n\t\"paths\" \"no\"\n}\n\"name\" \"Say \\\"Hi\\\"\"";
        assert_eq!(values(text, "path").collect::<Vec<_>>(), ["/mnt/games"]);
        assert_eq!(values(text, "name").next().unwrap(), "Say \"Hi\"");
        let list = b"\0shortcuts\0\x000\0\x02appid\0\x01\0\0\x80\x01AppName\0First\0\x001\0\x02appid\0\x02\0\0\x80\x01appname\0Second Game\0";
        assert_eq!(shortcut_name(list, 0x8000_0002).unwrap(), "Second Game");
        assert_eq!(shortcut_name(list, 3), None);
    }

    #[test]
    fn folders() {
        assert_eq!(folder("Half-Life 2: Episode One").unwrap(), "Half-Life 2 Episode One");
        assert_eq!(folder("../../etc").unwrap(), "etc");
        assert_eq!(folder(" .. "), None);
        assert_eq!(folder(&"ö".repeat(200)).unwrap().len(), 120);
    }
}
