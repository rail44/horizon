//! The executor the signals' library runs effects on: an effect waits
//! until the host asks for it ([`run_effects`]), and the host is told when
//! the first one waits.

use std::cell::{Cell, RefCell};

use any_spawner::Executor;

use super::{Task, host};

/// Runs the effects of the signals written since the last call: what the
/// host calls (`events.run-effects`), when the document may be changed.
/// A view does not; it writes signals.
pub fn run_effects() {
    Executor::poll_local();
}

/// One of the futures the signals' library runs its effects as.
struct Running {
    future: RefCell<Option<Task>>,
    /// It was woken (or has not run yet) and has not been polled since.
    ready: std::sync::atomic::AtomicBool,
}

// SAFETY: a plugin has one thread; the library asks for a waker that could
// be sent to another, and none is.
unsafe impl Send for Running {}
unsafe impl Sync for Running {}

impl std::task::Wake for Running {
    fn wake(self: std::sync::Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        use std::sync::atomic::Ordering;
        if !self.ready.swap(true, Ordering::Relaxed) {
            READY.with(|ready| ready.borrow_mut().push(self.clone()));
            effects_wait();
        }
    }
}

thread_local! {
    /// The effects that wait to be run.
    static READY: RefCell<Vec<std::sync::Arc<Running>>> = const { RefCell::new(Vec::new()) };
    /// The host has been told some wait, and has not run them since.
    static TOLD: Cell<bool> = const { Cell::new(false) };
}

/// Tells the host effects wait, once for all that do until it runs them.
fn effects_wait() {
    if !TOLD.replace(true) {
        host::effects_wait();
    }
}

/// What the signals' library runs effects on: they wait until the host
/// asks for them ([`run_effects`]), and the host is told when the first
/// one waits. So an effect runs only where the document may be changed,
/// whoever wrote the signal it read and wherever.
pub(super) struct Effects;

impl Effects {
    fn waits(future: Task) {
        let running = std::sync::Arc::new(Running {
            future: RefCell::new(Some(future)),
            ready: std::sync::atomic::AtomicBool::new(false),
        });
        std::task::Wake::wake(running);
    }
}

impl any_spawner::CustomExecutor for Effects {
    fn spawn(&self, future: any_spawner::PinnedFuture<()>) {
        Self::waits(future);
    }

    fn spawn_local(&self, future: any_spawner::PinnedLocalFuture<()>) {
        Self::waits(future);
    }

    fn poll_local(&self) {
        use std::sync::atomic::Ordering;
        // Until none waits: an effect may write what another reads.
        loop {
            let ready = READY.with(|ready| std::mem::take(&mut *ready.borrow_mut()));
            if ready.is_empty() {
                break;
            }
            for running in ready {
                running.ready.store(false, Ordering::Relaxed);
                // (Taken out while it is polled: polling it may wake it.)
                let Some(mut future) = running.future.borrow_mut().take() else {
                    continue;
                };
                let waker = std::task::Waker::from(running.clone());
                let mut context = std::task::Context::from_waker(&waker);
                if future.as_mut().poll(&mut context).is_pending() {
                    *running.future.borrow_mut() = Some(future);
                }
            }
        }
        TOLD.set(false);
    }
}
