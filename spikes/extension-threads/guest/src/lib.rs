//! One extension, run as two instances: one on the UI thread answering
//! the host at once (`ui`), one on a thread of its own doing the work
//! (`work`). A `Shared` value is written by the work side and read, as
//! the copy the host last gave it, by the UI side.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::pin::Pin;
use std::task::{Context, Poll};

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
    /// On the work side: the values set since the work last stopped to
    /// wait, the last of each.
    static SET: RefCell<Vec<(String, Vec<u8>)>> = RefCell::default();
}

impl Shared {
    /// On the work side: kept until the work stops to wait, then sent
    /// with whatever else was set meanwhile.
    fn set(&self, value: &[u8]) {
        SET.with(|set| {
            let mut set = set.borrow_mut();
            match set.iter_mut().find(|(name, _)| name == self.0) {
                Some((_, was)) => *was = value.to_vec(),
                None => set.push((self.0.to_string(), value.to_vec())),
            }
        });
    }

    /// On the work side: sent at once, apart from the others.
    fn set_alone(&self, value: &[u8]) {
        shared::set(self.0, value);
    }

    /// On the UI side: the copy, at once.
    fn get(&self) -> Option<Vec<u8>> {
        COPIES.with(|copies| copies.borrow().get(self.0).cloned())
    }
}

/// Sends what was set, all at once.
fn send_set() {
    let set = SET.with(|set| std::mem::take(&mut *set.borrow_mut()));
    if !set.is_empty() {
        shared::set_all(&set);
    }
}

/// The work, sending what it set each time it stops to wait: what an SDK
/// would wrap every task of the work side in.
struct Sending(Pin<Box<dyn Future<Output = ()>>>);

impl Future for Sending {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let polled = self.0.as_mut().poll(context);
        send_set();
        polled
    }
}

const STATE: Shared = Shared("state");
const DONE: Shared = Shared("done");
const LEFT: Shared = Shared("left");
const RIGHT: Shared = Shared("right");
const LEFT_ALONE: Shared = Shared("left-alone");
const RIGHT_ALONE: Shared = Shared("right-alone");

/// How much is written at once.
const PIECE: usize = 1 << 20;
/// How much an unpacking writes.
const UNPACKED: usize = 200 << 20;
/// How many pairs are set.
const PAIRS: u64 = 100_000;
/// How many rounds a computation goes.
const ROUNDS: u64 = 3_000_000_000;

struct Spike;

impl exports::spike::threads::ui::Guest for Spike {
    fn copied(name: String, value: Vec<u8>) {
        COPIES.with(|copies| copies.borrow_mut().insert(name, value));
    }

    fn key(key: String) -> bool {
        let posted: &[u8] = match key.as_str() {
            // Taken only while the work side is busy: decided from the
            // copy, during the dispatch.
            "esc" => return STATE.get().as_deref() == Some(b"busy"),
            "u" => b"unpack",
            "p" => b"pairs",
            "P" => b"pairs-alone",
            "c" => b"crunch",
            "q" => b"stop",
            _ => return false,
        };
        messages::post(posted);
        true
    }

    fn shown() -> String {
        let state = STATE.get().map(|state| String::from_utf8_lossy(&state).into_owned());
        format!(
            "state {} done {}",
            state.as_deref().unwrap_or("-"),
            number(DONE.get())
        )
    }

    fn read(name: String) -> Option<Vec<u8>> {
        COPIES.with(|copies| copies.borrow().get(&name).cloned())
    }
}

fn number(value: Option<Vec<u8>>) -> u64 {
    (value)
        .and_then(|value| <[u8; 8]>::try_from(value).ok())
        .map(u64::from_le_bytes)
        .unwrap_or(0)
}

impl exports::spike::threads::work::Guest for Spike {
    async fn run() {
        Sending(Box::pin(async {
            loop {
                match messages::next().await.as_slice() {
                    b"unpack" => unpack().await,
                    b"pairs" => pairs().await,
                    b"pairs-alone" => pairs_alone().await,
                    b"crunch" => crunch(),
                    b"stop" => return,
                    _ => {}
                }
            }
        }))
        .await
    }

    async fn ping() -> String {
        "pong".to_string()
    }
}

/// Writes `UNPACKED` bytes to a file in the directory lent, a piece at a
/// time, telling how far it has come.
async fn unpack() {
    STATE.set(b"busy");
    let mut file = std::fs::File::create("/scratch/unpacked").expect("the file");
    let piece = vec![7u8; PIECE];
    let mut done = 0u64;
    while (done as usize) < UNPACKED {
        file.write_all(&piece).expect("written");
        done += PIECE as u64;
        DONE.set(&done.to_le_bytes());
        wit_bindgen::yield_async().await;
    }
    STATE.set(b"idle");
}

/// Sets two values that go together, `PAIRS` times, stopping to wait
/// between.
async fn pairs() {
    for pair in 1..=PAIRS {
        LEFT.set(&pair.to_le_bytes());
        RIGHT.set(&pair.to_le_bytes());
        wit_bindgen::yield_async().await;
    }
}

/// As `pairs`, each value sent apart.
async fn pairs_alone() {
    for pair in 1..=PAIRS {
        LEFT_ALONE.set_alone(&pair.to_le_bytes());
        RIGHT_ALONE.set_alone(&pair.to_le_bytes());
        wit_bindgen::yield_async().await;
    }
}

/// Computes for a while without stopping to wait.
fn crunch() {
    STATE.set_alone(b"crunching");
    let mut x = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..ROUNDS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    DONE.set_alone(&std::hint::black_box(x).to_le_bytes());
    STATE.set_alone(b"crunched");
}

export!(Spike);
