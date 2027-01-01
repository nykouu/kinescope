//! Notices when an update replaced this program while it runs. Until it starts again, everything would stay as before.

use std::path::PathBuf;

/// The new program, if there is one
pub fn find() -> Option<PathBuf> {
    // That is what Linux calls it once the file behind it is another one.
    let own = std::fs::read_link("/proc/self/exe").ok()?;
    let path = PathBuf::from(own.to_str()?.strip_suffix(" (deleted)")?);
    path.is_file().then_some(path)
}
