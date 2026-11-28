//! An interface the shell's tests have one extension provide to another
//! (`tests/extension.rs`): the fixture uses it.
//!
//! The shell does not come with it.
#![cfg(target_family = "wasm")]

#[horizon_ui::plugin(
    name = "fixture-provider",
    title = "Fixture Provider",
    provides = ["counter", "horizon:ui/hosted-sessions"]
)]
mod fixture_provider {
    use std::cell::{Cell, RefCell};
    use std::task::{Poll, Waker};

    use exports::horizon_ext::fixture_provider::counter::{Guest, GuestTally};

    thread_local! {
        /// How many tallies are held.
        static HELD: Cell<u32> = const { Cell::new(0) };
        /// What was added last, and how many times anything has been.
        static ADDED: Cell<(u32, u64)> = const { Cell::new((0, 0)) };
        /// The calls of `added` that wait.
        static WAITING: RefCell<Vec<Waker>> = const { RefCell::new(Vec::new()) };
        /// The sessions it hosts that were terminated.
        static TERMINATED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub struct Tally(Cell<u32>);

    impl GuestTally for Tally {
        fn add(&self, n: u32) -> u32 {
            self.0.set(self.0.get() + n);
            ADDED.set((n, ADDED.get().1 + 1));
            for waiting in WAITING.take() {
                waiting.wake();
            }
            self.0.get()
        }
    }

    impl Drop for Tally {
        fn drop(&mut self) {
            HELD.set(HELD.get() - 1);
        }
    }

    impl Guest for HorizonPlugin {
        type Tally = Tally;

        fn open() -> exports::horizon_ext::fixture_provider::counter::Tally {
            HELD.set(HELD.get() + 1);
            exports::horizon_ext::fixture_provider::counter::Tally::new(Tally(Cell::new(0)))
        }

        fn held() -> u32 {
            HELD.get()
        }

        fn terminated() -> Vec<String> {
            TERMINATED.with_borrow(Clone::clone)
        }

        async fn added() -> u32 {
            let since = ADDED.get().1;
            std::future::poll_fn(|context| {
                let (added, times) = ADDED.get();
                if times != since {
                    return Poll::Ready(added);
                }
                WAITING.with_borrow_mut(|waiting| waiting.push(context.waker().clone()));
                Poll::Pending
            })
            .await
        }
    }

    // The sessions it hosts: each says what was last added to a tally,
    // and that changes when one is added to.
    use exports::horizon::ui::hosted_sessions;

    pub struct Hosted(String);

    impl hosted_sessions::GuestSession for Hosted {
        fn id(&self) -> String {
            self.0.clone()
        }

        fn summary(&self) -> hosted_sessions::Summary {
            let (added, times) = ADDED.get();
            hosted_sessions::Summary {
                title: Some(format!("hosted {}", &self.0[..8])),
                directory: Some("/tmp".to_string()),
                doing: match times {
                    0 => "running".to_string(),
                    _ => "waiting-for-input".to_string(),
                },
                detail: (times > 0).then(|| format!("added {added}")),
                attention: (times > 0).then_some(hosted_sessions::Attention::Input),
                working: times == 0,
                present: true,
                finished: false,
            }
        }

        async fn changed(&self) {
            let since = ADDED.get().1;
            std::future::poll_fn(|context| {
                if ADDED.get().1 != since {
                    return Poll::Ready(());
                }
                WAITING.with_borrow_mut(|waiting| waiting.push(context.waker().clone()));
                Poll::Pending
            })
            .await
        }

        async fn terminate(&self) {
            TERMINATED.with_borrow_mut(|terminated| terminated.push(self.0.clone()));
        }
    }

    impl hosted_sessions::Guest for HorizonPlugin {
        type Session = Hosted;

        async fn start(
            start: hosted_sessions::SessionStart,
        ) -> Result<hosted_sessions::Session, String> {
            Ok(hosted_sessions::Session::new(Hosted(format!(
                "started-in-{}",
                start.directory
            ))))
        }

        async fn resume(id: String) -> Result<hosted_sessions::Session, String> {
            Ok(hosted_sessions::Session::new(Hosted(id)))
        }
    }
}
