//! The agent's client and its view (`docs/agent-as-extension-design.md`,
//! board #114): speaks ACP to the agent's program the shell starts
//! (`horizon:ui/agent-program`), hosts the workspace's agent sessions
//! (`horizon:ui/hosted-sessions`), and provides them to other extensions
//! and to its own view (`horizon-ext:agent/sessions`).
#![cfg(target_family = "wasm")]

mod client;
mod rpc;
mod wait;

#[horizon_ui::plugin(
    name = "agent",
    title = "Agent",
    uses = ["agent-program"],
    provides = ["sessions", "horizon:ui/hosted-sessions"]
)]
mod agent {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::client::{self, Session};

    use exports::horizon::ui::hosted_sessions;
    use exports::horizon_ext::agent::sessions;

    /// A session held: whoever holds it keeps the extension, and the
    /// process the session is on.
    struct Holding(Rc<Session>);

    impl Holding {
        fn new(session: Rc<Session>) -> Self {
            session.holders.set(session.holders.get() + 1);
            Self(session)
        }
    }

    impl Drop for Holding {
        fn drop(&mut self) {
            self.0.holders.set(self.0.holders.get() - 1);
            client::tidy();
        }
    }

    /// A session as another extension, or the view, holds it.
    pub struct Held {
        session: Holding,
        /// How many of its messages it has been given.
        seen: Cell<usize>,
    }

    impl sessions::GuestSession for Held {
        fn id(&self) -> String {
            self.session.0.id.clone()
        }

        fn prompt(&self, text: String) {
            self.session.0.prompt(text);
        }

        fn messages(&self) -> Vec<String> {
            let (messages, seen) = self.session.0.messages_since(self.seen.get());
            self.seen.set(seen);
            messages
        }

        async fn changed(&self) {
            let session = &self.session.0;
            loop {
                if session.messages_since(self.seen.get()).1 != self.seen.get() {
                    return;
                }
                let now = session.changes.now();
                session.changes.past(now).await;
            }
        }

        fn approve(&self, tool_call: String) {
            self.session.0.approve(&tool_call);
        }

        fn deny(&self, tool_call: String, reason: Option<String>) {
            self.session.0.deny(&tool_call, reason);
        }

        fn cancel(&self) {
            self.session.0.cancel();
        }

        async fn set_option(&self, id: String, value: String) -> Result<(), String> {
            self.session.0.set_option(id, value).await
        }
    }

    impl sessions::Guest for HorizonPlugin {
        type Session = Held;

        async fn start(start: sessions::SessionStart) -> Result<sessions::Session, String> {
            let session = client::start(client::Start {
                directory: start.directory,
                instructions: start.instructions,
                read_only_tools: start.read_only_tools,
            })
            .await?;
            Ok(sessions::Session::new(Held {
                session: Holding::new(session),
                seen: Cell::new(0),
            }))
        }

        async fn resume(id: String) -> Result<sessions::Session, String> {
            let session = client::resume(&id).await?;
            Ok(sessions::Session::new(Held {
                session: Holding::new(session),
                seen: Cell::new(0),
            }))
        }
    }

    /// A session as the workspace keeps it.
    pub struct Kept {
        session: Holding,
        /// The change its summary was last read at.
        read: Cell<u64>,
    }

    impl hosted_sessions::GuestSession for Kept {
        fn id(&self) -> String {
            self.session.0.id.clone()
        }

        fn summary(&self) -> hosted_sessions::Summary {
            self.read.set(self.session.0.changes.now());
            let (title, directory, doing, detail) = self.session.0.summary();
            hosted_sessions::Summary {
                title,
                directory,
                doing,
                detail,
            }
        }

        async fn changed(&self) {
            self.session.0.changes.past(self.read.get()).await;
        }

        fn terminate(&self) {
            self.session.0.terminate();
        }
    }

    impl hosted_sessions::Guest for HorizonPlugin {
        type Session = Kept;

        async fn resume(id: String) -> Result<hosted_sessions::Session, String> {
            let session = client::resume(&id).await?;
            Ok(hosted_sessions::Session::new(Kept {
                session: Holding::new(session),
                read: Cell::new(0),
            }))
        }
    }
}
