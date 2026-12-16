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

    /// Lists the files the shell gives of a session it hosts, as
    /// `finder.list-files` gives them: the directory, the paths in the
    /// order they come, and how the listing ended; or why it was refused.
    #[command(
        title = "End Session",
        description = "Ask the shell to end the session it is given."
    )]
    pub fn end_session(session: String) {
        horizon_ui::guest::bindings::horizon::ui::session_control::terminate(&session);
    }

    /// How many sessions the workspace holds, which its manifest does not
    /// say it reads: the shell traps it.
    #[command(
        title = "Count Sessions",
        description = "Count the sessions of the workspace."
    )]
    pub fn count_sessions() -> Result<String, String> {
        let (state, _) = horizon_ui::guest::bindings::horizon::ui::workspace::workspace();
        Ok(state.sessions.len().to_string())
    }

    #[command(
        title = "List Files",
        description = "List the files under the directory the shell started a session it hosts in."
    )]
    pub async fn list_files(session: String) -> Result<String, String> {
        use horizon_ui::guest::finder;
        let finder::Listing {
            directory,
            mut items,
        } = finder::list_files(session).await?;
        let mut said = format!("{directory}\n");
        loop {
            let (_, read) = items.read(Vec::with_capacity(128)).await;
            if read.is_empty() {
                return Err("the listing ended without saying how".to_string());
            }
            for item in read {
                match item {
                    finder::ListingItem::Paths(paths) => {
                        for path in paths {
                            said.push_str(&path);
                            said.push('\n');
                        }
                    }
                    finder::ListingItem::Finished(end) => {
                        said.push_str(match end {
                            finder::ListingEnd::Complete => "complete",
                            finder::ListingEnd::Limited => "limited",
                            finder::ListingEnd::Incomplete => "incomplete",
                        });
                        return Ok(said);
                    }
                }
            }
        }
    }

    /// Reads a file of a session it hosts, eight bytes of it at most, under
    /// the directory `finder.directory` gives: what it holds, or why it
    /// was not read.
    #[command(
        title = "Read File",
        description = "Read a file under the directory the shell started a session it hosts in."
    )]
    pub async fn read_file(session: String, path: String) -> Result<String, String> {
        use horizon_ui::guest::{Unread, finder, read_under};
        let directory = finder::directory(session)
            .await
            .map_err(|why| format!("refused: {why}"))?;
        match read_under(&directory, &path, 8).await {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Err(Unread::TooLarge(size)) => Err(format!("too large: {size}")),
            Err(Unread::Refused(why)) => Err(format!("refused: {why}")),
        }
    }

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
        /// `ADDED`, as a signal, which the sessions it hosts follow.
        static FOLLOWED: Followed = horizon_ui::signal((0, 0));
    }

    /// What was added last, and how many times, as a signal and its setter.
    type Followed = (
        horizon_ui::Accessor<(u32, u64)>,
        horizon_ui::Setter<(u32, u64)>,
    );

    pub struct Tally(Cell<u32>);

    impl GuestTally for Tally {
        fn add(&self, n: u32) -> u32 {
            self.0.set(self.0.get() + n);
            ADDED.set((n, ADDED.get().1 + 1));
            FOLLOWED.with(|(_, set)| set.set(ADDED.get()));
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

    pub struct Hosted {
        id: String,
        /// What its summary is given under: it goes with this.
        owner: horizon_ui::Owner,
    }

    impl Hosted {
        fn session(id: String) -> hosted_sessions::Session {
            hosted_sessions::Session::new(Hosted {
                id,
                owner: horizon_ui::Owner::new(),
            })
        }
    }

    impl hosted_sessions::GuestSession for Hosted {
        fn id(&self) -> String {
            self.id.clone()
        }

        fn summary(
            &self,
        ) -> (
            hosted_sessions::Summary,
            wit_bindgen::StreamReader<hosted_sessions::Summary>,
        ) {
            let id = self.id.clone();
            let added = FOLLOWED.with(|(added, _)| *added);
            let summary = horizon_ui::Accessor::from(move || {
                let (added, times) = added.get();
                hosted_sessions::Summary {
                    title: Some(format!("hosted {}", &id[..8])),
                    directory: Some("/tmp".to_string()),
                    app: Some("provided".to_string()),
                    // (What the workspace and the session list are given.)
                    icon: Some(crate::ICON.to_string()),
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
            });
            self.owner
                .with(|| horizon_ui::guest::give(summary, wit_stream::new()))
        }

        async fn terminate(&self) {
            TERMINATED.with_borrow_mut(|terminated| terminated.push(self.id.clone()));
        }
    }

    impl hosted_sessions::Guest for HorizonPlugin {
        type Session = Hosted;

        async fn start(
            start: hosted_sessions::SessionStart,
        ) -> Result<hosted_sessions::Session, String> {
            if let Some((name, _)) = start.named.first() {
                return Err(format!("nothing takes `--{name}`"));
            }
            Ok(Hosted::session(format!("started-in-{}", start.directory)))
        }

        async fn resume(id: String) -> Result<hosted_sessions::Session, String> {
            Ok(Hosted::session(id))
        }
    }
}

/// The icon the fixture's sessions are shown with.
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><circle cx="8" cy="8" r="6"/></svg>"#;
