//! What a plugin runs apart from its views: the tasks it starts, what
//! ends them, the files it watches, and the host's states it follows and
//! gives back as streams.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use any_spawner::Executor;
use reactive_graph::effect::Effect;
use reactive_graph::owner::Owner;

use super::Task;
use super::bindings;
use super::effects::Effects;
use super::standard_bindings::wasi::clocks::monotonic_clock;
use crate::reactive::Accessor;

thread_local! {
    /// Tasks asked for and not started yet.
    static ASKED: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
    /// What wakes the task that starts them.
    static STARTER: RefCell<Option<std::task::Waker>> = const { RefCell::new(None) };
}

/// Runs `task` as one of the plugin's own tasks: it goes on after the call
/// that asked for it, the host giving it a turn whenever it is woken.
/// [`spawn`] for a task that says itself when it ends (a watch, a view
/// over the workspace), whatever it was started under.
pub fn spawn_unowned(task: impl std::future::Future<Output = ()> + 'static) {
    ASKED.with(|asked| asked.borrow_mut().push(Box::pin(task)));
    if let Some(starter) = STARTER.with(|starter| starter.borrow().clone()) {
        starter.wake();
    }
}

pub fn spawn(task: impl std::future::Future<Output = ()> + 'static) {
    // (Started by a view, it ends with that view: dropped, with what it
    // waits on, when what it was started under is let go of.)
    match Owner::current() {
        Some(_) => {
            let end = Rc::new(End::default());
            let ending = end.clone();
            crate::reactive::on_cleanup(move || ending.end());
            spawn_unowned(ended_by(end, task));
        }
        None => spawn_unowned(task),
    }
}

/// What ends a task ([`ended_by`]): ended, the task is woken, and drops
/// what it waits on.
#[derive(Default)]
pub(super) struct End {
    ended: Cell<bool>,
    waits: RefCell<Option<std::task::Waker>>,
}

impl End {
    pub(super) fn end(&self) {
        self.ended.set(true);
        if let Some(waker) = self.waits.borrow_mut().take() {
            waker.wake();
        }
    }
}

/// `task`, until `end` is ended.
pub(super) fn ended_by(
    end: Rc<End>,
    task: impl std::future::Future<Output = ()> + 'static,
) -> impl std::future::Future<Output = ()> + 'static {
    let mut task = Box::pin(task);
    std::future::poll_fn(move |context| {
        if end.ended.get() {
            return std::task::Poll::Ready(());
        }
        *end.waits.borrow_mut() = Some(context.waker().clone());
        task.as_mut().poll(context)
    })
}

/// Starts the task that starts the tasks asked for (`events.tasks`).
pub fn start_tasks() {
    wit_bindgen::spawn_local(std::future::poll_fn(|context| {
        STARTER.with(|starter| *starter.borrow_mut() = Some(context.waker().clone()));
        for task in ASKED.with(|asked| std::mem::take(&mut *asked.borrow_mut())) {
            wit_bindgen::spawn_local(task);
        }
        std::task::Poll::<()>::Pending
    }));
}

/// A file watched ([`watch`]): until it is dropped, `changed` is called
/// whenever the file changed and has sat still. `changed` reads
/// the file and writes signals, whose effects draw it; it does not
/// change the document itself, which may not be changed when it is
/// called.
pub struct Watch(Rc<End>);

impl Drop for Watch {
    /// The task that follows the file ends, with the stream it reads.
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Watches the file at `path` (`horizon:ui/files`' `changes`, a state
/// followed for each change).
pub fn watch(path: &str, changed: impl Fn() + 'static) -> Watch {
    // Watched from here on, not from when the task first runs: a change
    // before that would not be seen.
    let (_, mut changes) = bindings::horizon::ui::files::changes(path);
    let end = Rc::new(End::default());
    spawn_unowned(ended_by(end.clone(), async move {
        // (What it writes to signals is drawn when the host next runs the
        // plugin's effects: a task does not change the document.)
        while let Some(Ok(_)) = changes.next().await {
            changed();
        }
    }));
    Watch(end)
}

/// A state of the host's, as a function of `plugin.wit` gives it -- the
/// value as it is now, and a stream that gives the latest each time it
/// changes -- as a signal: followed for as long as what it was made under
/// lasts, and the stream let go of with it.
///
/// ```ignore
/// let workspace = guest::state(workspace::workspace());
/// ```
pub fn state<T: 'static>((now, mut changes): (T, wit_bindgen::StreamReader<T>)) -> Accessor<T> {
    let (value, set) = crate::reactive::signal(now);
    spawn(async move {
        while let Some(now) = changes.next().await {
            set.try_set(now);
        }
    });
    value
}

/// A state of the plugin's, for the host -- what a function a plugin
/// exports gives as `tuple<T, stream<T>>`, made of the signal `value` as
/// [`state`] makes one of it: its value now, and a stream that gives the
/// latest each time it changes (one the host has not read before the
/// next is skipped). Given until the host lets go of the stream, or what
/// it was made under goes. `stream` is a new stream of the plugin's
/// bindings, which only they make.
///
/// ```ignore
/// guest::give(summary, bindings::wit_stream::new())
/// ```
pub fn give<T: Clone + 'static>(
    value: Accessor<T>,
    (mut writer, reader): (wit_bindgen::StreamWriter<T>, wit_bindgen::StreamReader<T>),
) -> (T, wit_bindgen::StreamReader<T>) {
    let _ = Executor::init_local_custom_executor(Effects);
    let now = value.get_untracked();
    // The latest not yet given, and the task that waits for one.
    let latest: Rc<RefCell<(Option<T>, Option<std::task::Waker>)>> = Rc::default();
    let told = latest.clone();
    // (Its first run gives again what was given now, at worst: whether it
    // changed in between is not known without comparing.)
    Effect::new(move |_| {
        let now = value.get();
        let mut told = told.borrow_mut();
        told.0 = Some(now);
        if let Some(waits) = told.1.take() {
            waits.wake();
        }
    });
    spawn(async move {
        loop {
            let next = std::future::poll_fn(|context| {
                let mut latest = latest.borrow_mut();
                match latest.0.take() {
                    Some(next) => std::task::Poll::Ready(next),
                    None => {
                        latest.1 = Some(context.waker().clone());
                        std::task::Poll::Pending
                    }
                }
            })
            .await;
            // (Given back: the host has let go of the stream.)
            if writer.write_one(next).await.is_some() {
                break;
            }
        }
    });
    (now, reader)
}

/// Runs `task` as a job of the plugin's: apart from the view that starts
/// it, which may go before it is done, the plugin's instance kept while it
/// runs (`horizon:ui/jobs`).
pub fn job(task: impl std::future::Future<Output = ()> + 'static) {
    let held = bindings::horizon::ui::jobs::Job::new();
    spawn_unowned(async move {
        task.await;
        drop(held);
    });
}

/// What `work` comes to, where it does within `limit`; none, and `work`
/// given up, where it does not.
pub async fn within<T>(
    limit: std::time::Duration,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    let limit = u64::try_from(limit.as_nanos()).unwrap_or(u64::MAX);
    let mut over = std::pin::pin!(monotonic_clock::wait_for(limit));
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(|context| {
        if let std::task::Poll::Ready(done) = work.as_mut().poll(context) {
            return std::task::Poll::Ready(Some(done));
        }
        over.as_mut().poll(context).map(|()| None)
    })
    .await
}
