//! Tells people about saved clips and problems when they aren't looking at the window.

use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zbus::zvariant::Value;

const APP: &str = "io.github.nykouu.Kinescope";

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        title: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        timeout: i32,
    ) -> zbus::Result<u32>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action: &str) -> zbus::Result<()>;
}

#[derive(Clone)]
pub struct Notifier {
    bus: zbus::Connection,
    /// The clip behind each notification
    clips: Arc<Mutex<HashMap<u32, PathBuf>>>,
}

impl Notifier {
    pub fn new(bus: zbus::Connection) -> Self {
        let me = Notifier { bus, clips: Arc::default() };
        let n = me.clone();
        tokio::spawn(async move {
            let Ok(proxy) = NotificationsProxy::new(&n.bus).await else { return };
            let Ok(mut signals) = proxy.receive_action_invoked().await else { return };
            while let Some(signal) = signals.next().await {
                let Ok(a) = signal.args() else { continue };
                let clip = n.clips.lock().unwrap().remove(&a.id);
                if let Some(clip) = clip {
                    let _ = n.show_in_files(&clip).await;
                }
            }
        });
        me
    }

    /// Whether somebody is looking at Kinescope's window, which shows these things itself. It said so, and is still there.
    pub async fn is_watched(&self, watched: bool) -> bool {
        let Ok(bus) = zbus::fdo::DBusProxy::new(&self.bus).await else { return false };
        watched && bus.name_has_owner(APP.try_into().expect("a valid name")).await.unwrap_or(false)
    }

    pub async fn show(&self, title: &str, body: &str, clip: Option<PathBuf>) {
        let actions: &[&str] = if clip.is_some() { &["default", "Show in Files", "show", "Show in Files"] } else { &[] };
        let hints = HashMap::from([("desktop-entry", APP.into())]);
        let sent = async { NotificationsProxy::new(&self.bus).await?.notify("Kinescope", 0, APP, title, body, actions, hints, -1).await }.await;
        if let (Ok(id), Some(clip)) = (sent, clip) {
            let mut clips = self.clips.lock().unwrap();
            // Nobody clicks on very old ones.
            if clips.len() > 50 {
                clips.clear();
            }
            clips.insert(id, clip);
        }
    }

    async fn show_in_files(&self, clip: &std::path::Path) -> zbus::Result<()> {
        let uri = format!("file://{}", kinescope_core::names::percent(clip));
        self.bus
            .call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                "ShowItems",
                &(vec![uri], ""),
            )
            .await?;
        Ok(())
    }
}
