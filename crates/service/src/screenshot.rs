//! Takes a picture of the screen.

use kinescope_core::engine::{self, Role};
use kinescope_core::settings::Settings;
use kinescope_core::{clips, games, names};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// Somebody may have to choose a screen first.
const PATIENCE: Duration = Duration::from_secs(120);

pub async fn take(settings: Settings) -> Result<PathBuf, String> {
    let program = engine::find().ok_or("The recording engine is missing. engine/build.sh builds it")?;
    let folder = settings.screenshots();
    std::fs::create_dir_all(&folder).map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    if let Some(dir) = Role::Screenshot.token().parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    let file = names::screenshot(&folder, chrono::Local::now(), settings.picture.id());
    let child = Command::new(&program)
        .args(engine::arguments(&settings, Role::Screenshot, None, &file, Path::new("")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", program.display()))?;
    let done = tokio::time::timeout(PATIENCE, child.wait_with_output()).await.map_err(|_| "Taking the screenshot took too long")?.map_err(|e| e.to_string())?;
    if !done.status.success() || !file.exists() {
        if done.status.code() == Some(engine::CANCELLED) {
            return Err("No screen was chosen".into());
        }
        let text = String::from_utf8_lossy(&done.stderr).into_owned();
        let why = text.lines().rev().find_map(|l| l.strip_prefix("gsr error: ")).unwrap_or("the engine failed");
        return Err(format!("The screenshot could not be taken: {why}"));
    }
    let game = if settings.game_folders { tokio::task::spawn_blocking(games::running).await.ok().flatten() } else { None };
    Ok(match game {
        Some(game) => clips::into_folder(&file, &folder, &game).unwrap_or(file),
        None => file,
    })
}
