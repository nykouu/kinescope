//! The icon in the desktop's tray, for those who want one.

use crate::bus::Service;
use crate::job::{State, Status};
use kinescope_core::programs;
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Handle, MenuItem, ToolTip, TrayMethods};
use std::ffi::OsStr;
use tokio::sync::{mpsc, watch};
use zbus::object_server::InterfaceRef;

#[derive(Debug, PartialEq)]
enum Act {
    /// The same as a shortcut
    Press(&'static str),
    /// Opens the window. The token lets it come to the front.
    Open(Option<String>),
    NobodyShowsIt,
}

struct Icon {
    recording: State,
    replay: State,
    stream: State,
    muted: bool,
    acts: mpsc::UnboundedSender<Act>,
}

impl Icon {
    fn act(&self, act: Act) {
        let _ = self.acts.send(act);
    }

    /// What is captured right now, for people. Empty: nothing
    fn capturing(&self) -> Vec<&'static str> {
        let all = [(self.recording, "Recording"), (self.stream, "Live"), (self.replay, "Instant Replay is ready")];
        all.into_iter().filter(|(s, _)| *s == State::On).map(|(_, t)| t).collect()
    }
}

fn item(label: &str, id: &'static str, enabled: bool) -> MenuItem<Icon> {
    StandardItem { label: label.into(), enabled, activate: Box::new(move |i: &mut Icon, _| i.act(Act::Press(id))), ..Default::default() }.into()
}

fn check(label: &str, id: &'static str, checked: bool) -> MenuItem<Icon> {
    CheckmarkItem { label: label.into(), checked, activate: Box::new(move |i: &mut Icon, _| i.act(Act::Press(id))), ..Default::default() }.into()
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "io.github.nykouu.Kinescope".into()
    }

    fn title(&self) -> String {
        "Kinescope".into()
    }

    fn icon_name(&self) -> String {
        if self.capturing().is_empty() { "kinescope-tray-symbolic" } else { "kinescope-tray-recording-symbolic" }.into()
    }

    fn tool_tip(&self) -> ToolTip {
        let mut lines = self.capturing();
        if self.recording == State::Paused {
            lines.push("Recording is paused");
        }
        if self.muted {
            lines.push("The microphone is muted");
        }
        ToolTip { title: "Kinescope".into(), description: lines.join("\n"), ..Default::default() }
    }

    fn activate(&mut self, _: i32, _: i32, token: Option<String>) {
        self.act(Act::Open(token));
    }

    fn secondary_activate(&mut self, _: i32, _: i32, _: Option<String>) {
        self.act(Act::Press("overlay"));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let going = matches!(self.recording, State::On | State::Paused);
        vec![
            item(if self.recording == State::Off { "Start Recording" } else { "Stop Recording" }, "record", true),
            item(if self.recording == State::Paused { "Resume Recording" } else { "Pause Recording" }, "pause", going),
            item("Save Replay", "save", self.replay == State::On),
            item("Take Screenshot", "screenshot", true),
            item(if self.stream == State::Off { "Go Live" } else { "End Stream" }, "stream", true),
            MenuItem::Separator,
            check("Instant Replay", "replay", self.replay != State::Off),
            check("Mute Microphone", "mic", self.muted),
            MenuItem::Separator,
            item("Open Overlay", "overlay", true),
            StandardItem { label: "Open Kinescope".into(), activate: Box::new(|i: &mut Icon, token| i.act(Act::Open(token))), ..Default::default() }.into(),
            item("Quit and Stop Recording", "quit", true),
        ]
    }

    fn tray_unavailable(&self, _: ksni::Error) -> bool {
        self.act(Act::NobodyShowsIt);
        // It may come later: right after the login, or when a panel starts again.
        true
    }
}

/// Follows the setting and what is going on. `jobs`: recording, replay and stream. Never returns.
pub async fn watch(mut wanted: watch::Receiver<(bool, bool)>, mut jobs: [watch::Receiver<Status>; 3], service: InterfaceRef<Service>) {
    let (acts, mut chosen) = mpsc::unbounded_channel();
    let mut icon: Option<Handle<Icon>> = None;
    // Only somebody who just switched it on needs to hear that it can't be seen.
    let mut tell = false;
    loop {
        let (on, muted) = *wanted.borrow_and_update();
        let [recording, replay, stream] = jobs.each_mut().map(|j| j.borrow_and_update().state);
        match &icon {
            Some(handle) if on && !handle.is_stopped() => {
                handle.update(|i| (i.recording, i.replay, i.stream, i.muted) = (recording, replay, stream, muted)).await;
            }
            Some(handle) => {
                handle.shutdown().await;
                icon = None;
                continue;
            }
            None if on => {
                let new = Icon { recording, replay, stream, muted, acts: acts.clone() };
                match new.assume_sni_available(true).spawn().await {
                    Ok(handle) => icon = Some(handle),
                    Err(e) => {
                        eprintln!("tray: {e}");
                        service.get().await.recording.tell("The tray icon could not be shown".into());
                        // Nothing more to do until somebody switches it off and on again.
                        while wanted.changed().await.is_ok() && wanted.borrow_and_update().0 {}
                        continue;
                    }
                }
            }
            None => {}
        }
        let [a, b, c] = &mut jobs;
        tokio::select! {
            r = wanted.changed() => {
                if r.is_err() {
                    return;
                }
                tell = icon.is_none();
            }
            _ = a.changed() => {}
            _ = b.changed() => {}
            _ = c.changed() => {}
            Some(act) = chosen.recv() => match act {
                Act::Press(id) => {
                    let service = service.clone();
                    tokio::spawn(async move { service.get().await.press(&service, id).await });
                }
                Act::Open(token) => drop(open(token, &[])),
                Act::NobodyShowsIt if std::mem::take(&mut tell) => {
                    let why = "This desktop shows no tray icons. On GNOME, the AppIndicator extension adds them";
                    service.get().await.recording.tell(why.into());
                }
                Act::NobodyShowsIt => {}
            },
        }
    }
}

/// Opens the window, or what the arguments say. False: it isn't there
pub fn open(token: Option<String>, args: &[&OsStr]) -> bool {
    let mut command = tokio::process::Command::from(programs::command("kinescope"));
    command.args(args);
    // Lets it come to the front
    if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    match command.spawn() {
        Ok(mut child) => {
            tokio::spawn(async move { child.wait().await });
            true
        }
        Err(e) => {
            eprintln!("Could not open the window: {e}");
            false
        }
    }
}
