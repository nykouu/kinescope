//! Talks to a running engine over its control socket: one JSON object per line, answered by another.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Nobody is listening (yet), or the engine went away before it answered.
    Gone,
    TimedOut,
    /// The engine said no.
    Refused(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Gone => f.write_str("the engine is not running"),
            Error::TimedOut => f.write_str("the engine did not answer in time"),
            Error::Refused(why) => f.write_str(why),
        }
    }
}

/// Sends a request and waits for the answer. For saving and stopping that is the path of the finished file.
pub fn call(socket: &Path, name: &str, data: Value, timeout: Option<Duration>) -> Result<Option<String>, Error> {
    let gone = |e: std::io::Error| match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => Error::TimedOut,
        _ => Error::Gone,
    };
    let mut stream = UnixStream::connect(socket).map_err(|_| Error::Gone)?;
    stream.set_read_timeout(timeout).map_err(gone)?;
    let mut request = json!({ "id": 1, "name": name });
    if !data.is_null() {
        request["data"] = data;
    }
    stream.write_all(format!("{request}\n").as_bytes()).map_err(gone)?;
    let mut line = String::new();
    if BufReader::new(stream).read_line(&mut line).map_err(gone)? == 0 {
        return Err(Error::Gone);
    }
    let reply: Value = serde_json::from_str(&line).map_err(|_| Error::Refused("the engine gave an answer that makes no sense".into()))?;
    let text = reply["data"].as_str().map(str::to_owned);
    match reply["result"].as_str() {
        Some("ok") => Ok(text),
        _ => Err(Error::Refused(text.unwrap_or_else(|| "the engine refused without a reason".into()))),
    }
}

/// Returns once the engine is recording. It listens early, but only answers when it has started, which can take as long
/// as somebody needs to choose a screen. It has no request for this, so any answer counts.
pub fn wait_until_started(socket: &Path) -> Result<(), Error> {
    match call(socket, "ping", Value::Null, None) {
        Ok(_) | Err(Error::Refused(_)) => Ok(()),
        Err(e) => Err(e),
    }
}
