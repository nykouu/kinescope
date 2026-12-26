//! Follows which game is running, and whether something else records, for the settings that depend on it.

use crate::job::{Job, Order};
use kinescope_core::engine::{self, Role};
use kinescope_core::settings::Settings;
use kinescope_core::{games, others};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

const LOOK: Duration = Duration::from_secs(4);
/// A game that is gone for a moment may only be starting again, and people save the last moments after it ended.
const PATIENCE: u32 = 8;

pub struct Play {
    pub settings: Arc<Mutex<Settings>>,
    pub game: Arc<Mutex<Option<String>>>,
    pub replay: Job,
    /// Rung when the settings change
    pub again: Arc<Notify>,
    pub missing: u32,
    /// How often in a row something else was capturing the screen
    pub seen: u32,
}

impl Play {
    pub async fn run(mut self) {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(LOOK) => {}
                _ = self.again.notified() => {}
            }
            self.look().await;
        }
    }

    /// Looks once, and gives the job what follows from it.
    pub async fn look(&mut self) {
        let settings = self.settings.lock().unwrap().clone();
        let found = if settings.watches_games() { tokio::task::spawn_blocking(games::running).await.ok().flatten() } else { None };
        let before = self.game.lock().unwrap().clone();
        let mut now = found;
        if now.is_none() && before.is_some() && settings.watches_games() {
            self.missing += 1;
            if self.missing < PATIENCE {
                now = before.clone();
            }
        } else {
            self.missing = 0;
        }
        if now != before {
            *self.game.lock().unwrap() = now.clone();
            let engine = |g: &Option<String>| engine::arguments(&settings.clone().for_game(g.as_deref()), Role::Replay, None, Path::new(""), Path::new(""));
            // While it waits, this does nothing.
            if engine(&now) != engine(&before) && settings.replay_waits(before.as_deref()).is_none() && settings.replay_waits(now.as_deref()).is_none() {
                self.replay.send(Order::Restart);
            }
        }
        let other = if settings.replay.yields {
            tokio::task::spawn_blocking(move || others::capturing(settings.replay.yields_to_sharing)).await.ok().flatten()
        } else {
            None
        };
        self.seen = if other.is_some() { self.seen + 1 } else { 0 };
        // Something short, like a screenshot, isn't worth losing the replay.
        let other = other.filter(|o| o.sure || self.seen > 1).map(|o| o.what);
        self.replay.send(Order::Hold(other.or_else(|| settings.replay_waits(now.as_deref()))));
    }
}
