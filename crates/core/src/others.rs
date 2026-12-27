//! Finds out whether another program records or streams the screen.

use crate::programs;
use crate::settings::{config_home, home};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::SystemTime;
use std::{fs, process};

/// Programs that do nothing else, by the first 15 letters of their name. That is all the system keeps.
const RECORDERS: [(&str, &str); 3] = [(ENGINE, "GPU Screen Recorder"), ("wf-recorder", "wf-recorder"), ("wl-screenrec", "wl-screenrec")];
const ENGINE: &str = "gpu-screen-reco";
/// Recorders that get the picture from the desktop, like the apps that share the screen
const THROUGH_DESKTOP: [&str; 4] = ["kooha", "spectacle", "vokoscreenNG", "simplescreenrec"];
/// Desktops that show small live pictures of windows themselves
const DESKTOPS: [&str; 5] = ["plasmashell", "kwin_wayland", "kwin_x11", "gnome-shell", "cinnamon"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    /// For people: "OBS is recording"
    pub what: String,
    /// It said so itself. Otherwise it may be over in a moment, like a screenshot.
    pub sure: bool,
}

/// The first one that is found. Doesn't count engines this process has started. `sharing`: apps that share the screen,
/// such as Discord, count as well.
pub fn capturing(sharing: bool) -> Option<Other> {
    let names: HashMap<u64, String> =
        programs::processes("comm").into_iter().map(|(pid, name)| (pid, String::from_utf8_lossy(&name).trim().to_owned())).collect();
    if names.values().any(|n| is_obs(n)) {
        if let Some(what) = newest_log(&obs_folders()).and_then(|f| fs::read(f).ok()).and_then(|t| obs(&String::from_utf8_lossy(&t))) {
            return Some(Other { what: format!("OBS is {what}"), sure: true });
        }
    }
    let ours = |pid: u64| {
        // Inside a Flatpak, processes have other numbers than outside.
        if programs::is_flatpak() {
            let group = programs::system("cat").arg(format!("/proc/{pid}/cgroup")).stdin(Stdio::null()).output();
            return group.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("io.github.nykouu.Kinescope"));
        }
        fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| parent(&s)) == Some(process::id().into())
    };
    let recorder = names.iter().find_map(|(pid, name)| {
        let found = RECORDERS.iter().find(|(n, _)| n == name)?;
        (!(name == ENGINE && ours(*pid))).then_some(found.1)
    });
    let name = recorder.map(str::to_owned).or_else(|| {
        let out = programs::system("pw-dump").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        watcher(&serde_json::from_slice(&out.stdout).ok()?, &names, sharing)
    })?;
    Some(Other { what: format!("{name} is capturing the screen"), sure: false })
}

fn is_obs(name: &str) -> bool {
    name == "obs" || name == ".obs-wrapped"
}

fn obs_folders() -> [PathBuf; 2] {
    [
        if programs::is_flatpak() { home().join(".config") } else { config_home() }.join("obs-studio/logs"),
        home().join(".var/app/com.obsproject.Studio/config/obs-studio/logs"),
    ]
}

/// OBS begins a new one every time, so the newest belongs to the one that is running.
fn newest_log(folders: &[PathBuf]) -> Option<PathBuf> {
    let time = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let files = folders.iter().filter_map(|f| fs::read_dir(f).ok()).flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|e| e == "txt")).max_by_key(|p| time(p))
}

/// What OBS does, from what it wrote down: "12:30:01.123: ==== Recording Start ====…"
fn obs(log: &str) -> Option<&'static str> {
    let on = |what: &str| {
        let (start, stop) = (format!("==== {what} Start ="), format!("==== {what} Stop ="));
        log.lines().rev().find_map(|l| if l.contains(&start) { Some(true) } else { l.contains(&stop).then_some(false) }).unwrap_or(false)
    };
    if on("Streaming") {
        Some("streaming")
    } else {
        on("Recording").then_some("recording")
    }
}

fn parent(stat: &str) -> Option<u64> {
    // The name before it may have spaces and brackets.
    stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

/// Which program receives a picture of the screen through PipeWire, as Discord, browsers and most recorders do.
fn watcher(graph: &Value, names: &HashMap<u64, String>, sharing: bool) -> Option<String> {
    let of = |kind: &'static str| graph.as_array().into_iter().flatten().filter(move |o| o["type"].as_str().is_some_and(|t| t.ends_with(kind)));
    let props = |id: &Value, kind| of(kind).find(|o| o["id"] == *id).map(|o| &o["info"]["props"]);
    let end = |link: &Value, end: &str| {
        let info = &link["info"];
        let id = &info[format!("{end}-node-id")];
        if id.is_null() {
            info["props"][format!("link.{end}.node")].clone()
        } else {
            id.clone()
        }
    };
    of(":Link").find_map(|link| {
        let from = props(&end(link, "output"), ":Node")?;
        let to_id = end(link, "input");
        let to = props(&to_id, ":Node")?;
        let is_video = |p: &Value, class: &[&str]| p["media.class"].as_str().is_some_and(|c| class.contains(&c));
        // Cameras send pictures too, but they are devices.
        let camera = ["device.api", "device.id"].iter().any(|k| !from[*k].is_null()) || from["media.role"] == "Camera";
        if !is_video(from, &["Stream/Output/Video", "Video/Source"]) || camera || !is_video(to, &["Stream/Input/Video"]) {
            return None;
        }
        if !of(":Node").any(|n| n["id"] == to_id && n["info"]["state"] == "running") {
            return None;
        }
        let client = props(&to["client.id"], ":Client").unwrap_or(&Value::Null);
        let program = client["pipewire.sec.pid"].as_u64().and_then(|pid| names.get(&pid)).map(String::as_str).unwrap_or_default();
        // Ours would count itself. OBS shows a preview without recording, and is asked in another way. Other engines were found before.
        if program == ENGINE || is_obs(program) || DESKTOPS.contains(&program) {
            return None;
        }
        if !sharing && !THROUGH_DESKTOP.contains(&program) {
            return None;
        }
        let name = client["application.name"].as_str().filter(|n| !n.is_empty()).unwrap_or(program);
        Some(if name.is_empty() { "Another app".into() } else { name.to_owned() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_obs_does() {
        let line = |what: &str| format!("12:00:00.000: ==== {what} ===============================================\n");
        let mut log = String::from("11:59:00.000: OBS 31.0.0 (linux)\n");
        assert_eq!(obs(&log), None);
        log += &line("Recording Start");
        assert_eq!(obs(&log), Some("recording"));
        log += &line("Streaming Start");
        assert_eq!(obs(&log), Some("streaming"));
        log += &line("Streaming Stop");
        assert_eq!(obs(&log), Some("recording"));
        log += &line("Recording Stop");
        log += &line("Replay Buffer Start");
        assert_eq!(obs(&log), None);
    }

    #[test]
    fn parents() {
        assert_eq!(parent("12 (a) b (c) S 7 12 12 0"), Some(7));
    }

    #[test]
    fn who_watches_the_screen() {
        let graph = |from: Value, state: &str, app: &str, pid: u64| {
            json!([
                {"id": 32, "type": "PipeWire:Interface:Node", "info": {"state": "running", "props": from}},
                {"id": 35, "type": "PipeWire:Interface:Client", "info": {"props": {"application.name": app, "pipewire.sec.pid": pid}}},
                {"id": 36, "type": "PipeWire:Interface:Node", "info": {"state": state, "props": {"media.class": "Stream/Input/Video", "client.id": 35}}},
                {"id": 40, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 32, "input-node-id": 36, "state": "active"}},
            ])
        };
        let names = HashMap::from([(1, "Discord".to_owned()), (2, "obs".into()), (3, ENGINE.into()), (4, "plasmashell".into()), (5, "kooha".into())]);
        let screen = json!({"media.class": "Stream/Output/Video", "node.name": "kwin-screencast-DP-1"});
        let who = |g: Value| watcher(&g, &names, true);
        assert_eq!(who(graph(screen.clone(), "running", "WEBRTC VoiceEngine", 1)).unwrap(), "WEBRTC VoiceEngine");
        assert_eq!(who(graph(screen.clone(), "running", "", 1)).unwrap(), "Discord");
        assert_eq!(who(graph(screen.clone(), "suspended", "Discord", 1)), None);
        for pid in [2, 3, 4] {
            assert_eq!(who(graph(screen.clone(), "running", "x", pid)), None, "{pid}");
        }
        assert_eq!(who(graph(json!({"media.class": "Video/Source", "device.api": "v4l2"}), "running", "Firefox", 1)), None, "a camera");
        assert!(who(graph(json!({"media.class": "Video/Source", "node.name": "xdg-desktop-portal-hyprland"}), "running", "Firefox", 1)).is_some());
        assert_eq!(who(json!([])), None);
        // Only what records
        assert_eq!(watcher(&graph(screen.clone(), "running", "Discord", 1), &names, false), None);
        assert_eq!(watcher(&graph(screen, "running", "Kooha", 5), &names, false).unwrap(), "Kooha");
    }
}
