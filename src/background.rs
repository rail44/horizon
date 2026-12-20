//! Work done off the UI thread, which the UI thread waits on without the
//! page waiting: how a view reads a store or asks a daemon.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::wake::Wake;

#[derive(Clone, Default)]
pub struct Background {
    wake: Wake,
}

impl Background {
    /// `wake` makes the page poll, so that what came back is taken in.
    pub fn new(wake: Wake) -> Self {
        Self { wake }
    }

    /// Runs `work` on a thread of its own: what it comes back with, for
    /// the UI thread to wait on (what `Accessor::load` reads, a task it
    /// spawns). Work that panics never comes back.
    pub fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Coming<T> {
        let (came, coming) = tokio::sync::oneshot::channel();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let _ = came.send(work());
            wake.wake();
        });
        Coming(coming)
    }
}

/// What work off the UI thread comes back with ([`Background::run`]).
pub struct Coming<T>(tokio::sync::oneshot::Receiver<T>);

impl<T> Future for Coming<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<T> {
        match Pin::new(&mut self.0).poll(context) {
            Poll::Ready(Ok(came)) => Poll::Ready(came),
            // (Work that panicked: nothing comes.)
            Poll::Ready(Err(_)) | Poll::Pending => Poll::Pending,
        }
    }
}
