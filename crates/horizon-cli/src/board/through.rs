//! A project's board as this process reads and writes it: the store's
//! file read here, each write handed to the board's one writer -- the
//! board extension's instance in the running Horizon -- over the control
//! socket (`docs/board-as-extension-design.md`).

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use horizon_board::write::{Reply, Request};
use horizon_board::{Store, StoreError};
use horizon_control::contract::{EnvelopeBody, Invoke};

use crate::client::Connection;
use crate::commands::wave;

/// How long a write may take to be answered.
const ANSWERED_WITHIN: Duration = Duration::from_secs(30);

/// The board of the project `dir` is in, written through the running
/// Horizon at its control socket `socket`.
pub fn store_for(dir: &Path, socket: &Path) -> Result<Store, StoreError> {
    let (root, events) = horizon_board::locate(dir)?;
    let socket = socket.to_path_buf();
    let project = root.to_string_lossy().into_owned();
    Ok(Store::through(events, move |request| {
        write_through(&socket, &project, request)
    }))
}

/// Hands `request` to the board extension's `write` at `socket`, for
/// `project`: what it answers, or why it was not written.
fn write_through(socket: &PathBuf, project: &str, request: Request) -> Result<Reply, StoreError> {
    let unreached = |error: String| {
        StoreError::Io(std::io::Error::other(format!(
            "the board is written by the running Horizon, and none answers at {}: {error}",
            socket.display()
        )))
    };
    let stream = UnixStream::connect(socket).map_err(|error| unreached(error.to_string()))?;
    stream.set_read_timeout(Some(ANSWERED_WITHIN))?;
    let mut connection = Connection::new(BufReader::new(stream.try_clone()?), stream);
    connection
        .handshake()
        .map_err(|error| unreached(error.to_string()))?;
    let invoke = Invoke {
        command: "plugin-command".to_string(),
        args: serde_json::json!({
            "extension": "board",
            "name": "write",
            "arguments": [wave(project), wave(&serde_json::to_string(&request)?)],
        }),
    };
    let answered = connection
        .send_request(crate::commands::Request::Invoke(invoke))
        .map_err(|error| StoreError::Invalid(error.to_string()))?;
    match answered {
        EnvelopeBody::Answered { text } => Ok(serde_json::from_str(&text)?),
        other => Err(StoreError::Invalid(format!(
            "an answer of another kind: {other:?}"
        ))),
    }
}
