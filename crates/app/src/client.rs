//! The connection to the background service.

use gtk::gio::prelude::*;
use gtk::glib::Variant;
use gtk::{gio, glib};
use std::time::Duration;

const NAME: &str = "io.github.nykouu.Kinescope.Service";
const PATH: &str = "/io/github/nykouu/Kinescope/Service";
const INTERFACE: &str = "io.github.nykouu.Kinescope.Service1";

#[derive(Clone)]
pub struct Client(gio::DBusProxy);

#[allow(dead_code)]
pub enum Signal {
    Saved { path: String, kind: String },
    Problem { message: String },
}

#[allow(dead_code)] // The window and the overlay each use a part of it.
impl Client {
    /// Connects, and starts the service if D-Bus doesn't do it.
    pub async fn connect() -> Result<Self, String> {
        let proxy = Self::proxy().await?;
        if proxy.name_owner().is_some() {
            return Ok(Client(proxy));
        }
        kinescope_core::programs::command("kinescope-service").spawn().map_err(|e| format!("Could not start the background service: {e}"))?;
        for _ in 0..100 {
            glib::timeout_future(Duration::from_millis(50)).await;
            // A new one each time: its properties are only read at the beginning.
            let proxy = Self::proxy().await?;
            if proxy.name_owner().is_some() {
                return Ok(Client(proxy));
            }
        }
        Err("The background service did not start".into())
    }

    async fn proxy() -> Result<gio::DBusProxy, String> {
        gio::DBusProxy::for_bus_future(gio::BusType::Session, gio::DBusProxyFlags::NONE, None, NAME, PATH, INTERFACE).await.map_err(say)
    }

    /// Waits as long as it takes: somebody may be choosing a screen.
    async fn call(&self, method: &str, args: Option<Variant>) -> Result<Variant, String> {
        self.0.call_future(method, args.as_ref(), gio::DBusCallFlags::NONE, i32::MAX).await.map_err(say)
    }

    async fn text(&self, method: &str, args: Option<Variant>) -> Result<String, String> {
        Ok(self.call(method, args).await?.child_value(0).str().unwrap_or_default().to_owned())
    }

    pub async fn start_recording(&self) -> Result<(), String> {
        self.call("StartRecording", None).await.map(drop)
    }

    pub async fn stop_recording(&self) -> Result<(), String> {
        self.call("StopRecording", None).await.map(drop)
    }

    pub async fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.call("SetPaused", Some((paused,).to_variant())).await.map(drop)
    }

    pub async fn set_replay(&self, on: bool) -> Result<(), String> {
        self.call("SetReplay", Some((on,).to_variant())).await.map(drop)
    }

    /// The last seconds, or everything with 0
    pub async fn save_replay(&self, seconds: u32) -> Result<(), String> {
        self.call("SaveReplay", Some((seconds,).to_variant())).await.map(drop)
    }

    pub async fn start_stream(&self) -> Result<(), String> {
        self.call("StartStream", None).await.map(drop)
    }

    pub async fn stop_stream(&self) -> Result<(), String> {
        self.call("StopStream", None).await.map(drop)
    }

    pub async fn set_stream_key(&self, site: &str, key: &str) -> Result<(), String> {
        self.call("SetStreamKey", Some((site, key).to_variant())).await.map(drop)
    }

    pub async fn has_stream_key(&self, site: &str) -> bool {
        self.call("HasStreamKey", Some((site,).to_variant())).await.ok().and_then(|v| v.child_value(0).get()).unwrap_or(false)
    }

    pub async fn stream_elapsed(&self) -> Result<u64, String> {
        Ok(self.call("StreamElapsed", None).await?.child_value(0).get().unwrap_or(0))
    }

    pub async fn take_screenshot(&self) -> Result<(), String> {
        self.call("TakeScreenshot", None).await.map(drop)
    }

    pub async fn set_mic_muted(&self, muted: bool) -> Result<(), String> {
        self.call("SetMicMuted", Some((muted,).to_variant())).await.map(drop)
    }

    pub async fn set_camera_hidden(&self, hidden: bool) -> Result<(), String> {
        self.call("SetCameraHidden", Some((hidden,).to_variant())).await.map(drop)
    }

    /// Keeps the camera running for a few seconds. Gives what is wrong with it.
    pub async fn look_at_camera(&self) -> Result<String, String> {
        self.text("LookAtCamera", None).await
    }

    pub async fn choose_screen(&self) -> Result<(), String> {
        self.call("ChooseScreen", None).await.map(drop)
    }

    pub async fn apply_settings(&self, json: &str) -> Result<(), String> {
        self.call("ApplySettings", Some((json,).to_variant())).await.map(drop)
    }

    pub async fn note(&self, kind: &str) -> Result<String, String> {
        self.text("Note", Some((kind,).to_variant())).await
    }

    pub async fn elapsed(&self) -> Result<u64, String> {
        Ok(self.call("Elapsed", None).await?.child_value(0).get().unwrap_or(0))
    }

    pub async fn toggle_overlay(&self) -> Result<(), String> {
        self.call("ToggleOverlay", None).await.map(drop)
    }

    /// False: the desktop has no dialog for it.
    pub async fn configure_shortcuts(&self) -> Result<bool, String> {
        Ok(self.call("ConfigureShortcuts", None).await?.child_value(0).get().unwrap_or(false))
    }

    pub async fn set_watched(&self, watched: bool) {
        let _ = self.call("SetWatched", Some((watched,).to_variant())).await;
    }

    pub async fn quit(&self) {
        let _ = self.call("Quit", None).await;
    }

    /// Settings, Recording, Replay, Stream or Shortcuts.
    pub fn property(&self, name: &str) -> String {
        self.0.cached_property(name).and_then(|v| v.str().map(str::to_owned)).unwrap_or_default()
    }

    pub fn on_change(&self, f: impl Fn() + Clone + 'static) {
        let g = f.clone();
        self.0.connect_local("g-properties-changed", false, move |_| {
            f();
            None
        });
        self.0.connect_notify_local(Some("g-name-owner"), move |_, _| g());
    }

    pub fn is_there(&self) -> bool {
        self.0.name_owner().is_some()
    }

    pub fn on_signal(&self, f: impl Fn(Signal) + 'static) {
        self.0.connect_local("g-signal", false, move |values| {
            let name = values[2].get::<String>().ok()?;
            let args = values[3].get::<Variant>().ok()?;
            let text = |i| args.child_value(i).str().unwrap_or_default().to_owned();
            match name.as_str() {
                "ClipSaved" => f(Signal::Saved { path: text(0), kind: text(1) }),
                "Problem" => f(Signal::Problem { message: text(1) }),
                _ => {}
            }
            None
        });
    }
}

fn say(mut e: glib::Error) -> String {
    gio::DBusError::strip_remote_error(&mut e);
    e.message().to_owned()
}
