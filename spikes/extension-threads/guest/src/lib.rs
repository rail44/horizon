//! One extension, run as two instances: one on the UI thread answering
//! the host at once (`ui`), one on a thread of its own doing the work
//! (`work`). A `Shared` value is written by the work side and read, as
//! the copy the host last gave it, by the UI side.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;

wit_bindgen::generate!({
    path: "../wit",
    world: "spike",
});

use spike::threads::{messages, shared};

/// A value the work side writes and the UI side reads, by its name.
struct Shared(&'static str);

thread_local! {
    /// On the UI side: each shared value as the host last gave it.
    static COPIES: RefCell<HashMap<String, Vec<u8>>> = RefCell::default();
}

impl Shared {
    /// On the work side.
    fn set(&self, value: &[u8]) {
        shared::set(self.0, value);
    }

    /// On the UI side: the copy, at once.
    fn get(&self) -> Option<Vec<u8>> {
        COPIES.with(|copies| copies.borrow().get(self.0).cloned())
    }
}

const STATE: Shared = Shared("state");
const DONE: Shared = Shared("done");

/// How much is written at once.
const PIECE: usize = 1 << 20;
/// How much an unpacking writes.
const UNPACKED: usize = 200 << 20;

struct Spike;

impl exports::spike::threads::ui::Guest for Spike {
    fn copied(name: String, value: Vec<u8>) {
        COPIES.with(|copies| copies.borrow_mut().insert(name, value));
    }

    fn key(key: String) -> bool {
        match key.as_str() {
            // Taken only while the work side is busy: decided from the
            // copy, during the dispatch.
            "esc" => STATE.get().as_deref() == Some(b"busy"),
            "u" => {
                messages::post(b"unpack");
                true
            }
            "q" => {
                messages::post(b"stop");
                true
            }
            _ => false,
        }
    }

    fn shown() -> String {
        let state = STATE.get().map(|state| String::from_utf8_lossy(&state).into_owned());
        let done = (DONE.get())
            .and_then(|done| <[u8; 8]>::try_from(done).ok())
            .map(u64::from_le_bytes);
        format!(
            "state {} done {}",
            state.as_deref().unwrap_or("-"),
            done.unwrap_or(0)
        )
    }
}

impl exports::spike::threads::work::Guest for Spike {
    async fn run() {
        loop {
            match messages::next().await.as_slice() {
                b"unpack" => unpack(),
                b"stop" => return,
                _ => {}
            }
        }
    }
}

/// Writes `UNPACKED` bytes to a file in the directory lent, a piece at a
/// time, telling how far it has come.
fn unpack() {
    STATE.set(b"busy");
    let mut file = std::fs::File::create("/scratch/unpacked").expect("the file");
    let piece = vec![7u8; PIECE];
    let mut done = 0u64;
    while (done as usize) < UNPACKED {
        file.write_all(&piece).expect("written");
        done += PIECE as u64;
        DONE.set(&done.to_le_bytes());
    }
    STATE.set(b"idle");
}

export!(Spike);
