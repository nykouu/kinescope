//! Asks the system to wait a moment before sleeping, so recordings are finished properly.

use crate::job::{Job, Order};
use futures_util::StreamExt;
use std::time::Duration;
use tokio::sync::oneshot;
use zbus::zvariant::OwnedFd;

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
trait Login {
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// The system waits 5 seconds by default. Finishing goes on after that, but the lock is let go in time.
const PATIENCE: Duration = Duration::from_millis(4500);

pub async fn watch(jobs: Vec<Job>) -> zbus::Result<()> {
    let bus = zbus::Connection::system().await?;
    let login = LoginProxy::new(&bus).await?;
    let mut signals = login.receive_prepare_for_sleep().await?;
    let hold = || login.inhibit("sleep", "Kinescope", "Finishing the recording", "delay");
    let mut lock = hold().await.map_err(|e| eprintln!("Sleep can't be delayed: {e}")).ok();
    while let Some(signal) = signals.next().await {
        if signal.args()?.start {
            let done: Vec<_> = jobs
                .iter()
                .map(|j| {
                    let (tx, rx) = oneshot::channel();
                    j.send(Order::Sleep(tx));
                    rx
                })
                .collect();
            let _ = tokio::time::timeout(PATIENCE, futures_util::future::join_all(done)).await;
            lock = None;
        } else {
            if lock.is_none() {
                lock = hold().await.ok();
            }
            jobs.iter().for_each(|j| j.send(Order::Wake));
        }
    }
    drop(lock);
    Ok(())
}
