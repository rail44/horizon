//! The host's interfaces a plugin imports, other than the document's:
//! the desktop, its pane, the theme, the agent's program, its jobs, the
//! sessions, the keys, the workspace, a modal and its files.

use super::*;

impl super::horizon::ui::desktop::Host for State {
    fn open_url(&mut self, url: String) -> wasmtime::Result<()> {
        self.ask(Asked::OpenUrl(url));
        Ok(())
    }
}

impl super::horizon::ui::pane::Host for State {
    fn set_state(&mut self, view: u64, state: String) -> wasmtime::Result<()> {
        self.ask(Asked::SetState(view, state));
        Ok(())
    }

    fn show(
        &mut self,
        asking: Option<u64>,
        view: String,
        state: String,
        place: super::horizon::ui::pane::Place,
    ) -> wasmtime::Result<()> {
        use super::horizon::ui::pane::Place as Said;
        let place = match place {
            Said::Beside => Place::Beside,
            Said::Here => Place::Here,
            Said::NewTab => Place::NewTab,
        };
        let shown = Show {
            asking,
            view,
            state,
            place,
        };
        self.ask(Asked::Show(shown));
        Ok(())
    }
}

/// A seed as the boundary carries it.
pub(super) fn carried(seed: &Seed) -> super::horizon::ui::theme::Seed {
    use super::horizon::ui::theme::Accent;
    super::horizon::ui::theme::Seed {
        surface_base: seed.surface_base,
        hues: seed.hues.to_vec(),
        accent: match seed.accent {
            AccentValue::Slot(slot) => {
                let place = HueSlot::ALL.iter().position(|other| *other == slot);
                Accent::Hue(place.unwrap_or(0) as u8)
            }
            AccentValue::Hex(color) => Accent::Color(color),
        },
        text_contrast: seed.text_contrast,
    }
}

/// The seed a plugin handed over; what is not one is the plugin's fault.
fn seed_of(carried: super::horizon::ui::theme::Seed) -> wasmtime::Result<Seed> {
    use super::horizon::ui::theme::Accent;
    let none = |what: &str| wasmtime::Error::msg(format!("a seed with {what}"));
    let hues: [u32; 6] = (carried.hues.try_into()).map_err(|_| none("other than six hues"))?;
    let accent = match carried.accent {
        Accent::Hue(place) => AccentValue::Slot(
            *(HueSlot::ALL.get(place as usize)).ok_or_else(|| none("an accent that is no hue"))?,
        ),
        Accent::Color(color) => AccentValue::Hex(color),
    };
    Ok(Seed {
        surface_base: carried.surface_base,
        hues,
        accent,
        text_contrast: Seed::clamp_contrast(carried.text_contrast),
    })
}

impl super::horizon::ui::theme::Host for State {
    fn path(&mut self) -> wasmtime::Result<Option<String>> {
        self.may("theme", "path")?;
        let path = (self.theme.as_ref()).and_then(|(_, path)| path.as_ref());
        Ok(path.map(|path| path.to_string_lossy().into_owned()))
    }

    fn apply(&mut self, seed: super::horizon::ui::theme::Seed) -> wasmtime::Result<()> {
        self.may("theme", "apply")?;
        let seed = seed_of(seed)?;
        self.ask(Asked::ApplyTheme(seed));
        Ok(())
    }
}

impl<T: Send> super::horizon::ui::theme::HostWithStore<T> for HasSelf<State> {
    fn theme(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(
        super::horizon::ui::theme::Seed,
        StreamReader<super::horizon::ui::theme::Seed>,
    )> {
        let state = host.get();
        state.may("theme", "theme")?;
        let (feed, _) = (state.theme.as_ref())
            .ok_or_else(|| wasmtime::Error::msg("the theme is not given to this plugin"))?;
        let feed = feed.clone();
        feed.given(&mut host)
    }

    async fn save(
        accessor: &Accessor<T, Self>,
        seed: super::horizon::ui::theme::Seed,
    ) -> wasmtime::Result<Result<String, String>> {
        let seed = seed_of(seed)?;
        let (answer, answered) = tokio::sync::oneshot::channel();
        accessor.with(|mut access| -> wasmtime::Result<()> {
            let state = access.get();
            state.may("theme", "save")?;
            state.ask(Asked::SaveTheme(seed, answer));
            Ok(())
        })?;
        // (Whoever shows the plugin answers once the poll this was asked
        // in is over.)
        Ok(answered
            .await
            .unwrap_or_else(|_| Err("the theme is not given to this plugin".to_string())))
    }
}

impl super::horizon::ui::settings::Host for State {}

/// Leaves `value` to be put at `key` in the plugin's settings, and waits
/// for how that went.
async fn put_setting<T: Send>(
    accessor: &Accessor<T, HasSelf<State>>,
    item: &str,
    key: Vec<String>,
    value: Option<toml::Value>,
) -> wasmtime::Result<Result<(), String>> {
    let (answer, answered) = tokio::sync::oneshot::channel();
    accessor.with(|mut access| -> wasmtime::Result<()> {
        let state = access.get();
        state.may("settings", item)?;
        state.ask(Asked::PutSetting(key, value, answer));
        Ok(())
    })?;
    Ok(answered
        .await
        .unwrap_or_else(|_| Err("its settings are not given to this plugin".to_string())))
}

impl<T: Send> super::horizon::ui::settings::HostWithStore<T> for HasSelf<State> {
    fn settings(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(String, StreamReader<String>)> {
        let state = host.get();
        state.may("settings", "settings")?;
        let feed = (state.settings.clone())
            .ok_or_else(|| wasmtime::Error::msg("its settings are not given to this plugin"))?;
        feed.given(&mut host)
    }

    async fn set(
        accessor: &Accessor<T, Self>,
        key: Vec<String>,
        value: String,
    ) -> wasmtime::Result<Result<(), String>> {
        match crate::extension_settings::value_of(&value) {
            Ok(value) => put_setting(accessor, "set", key, Some(value)).await,
            Err(error) => Ok(Err(error)),
        }
    }

    async fn remove(
        accessor: &Accessor<T, Self>,
        key: Vec<String>,
    ) -> wasmtime::Result<Result<(), String>> {
        put_setting(accessor, "remove", key, None).await
    }
}

impl State {
    pub(super) fn agent_program(
        &self,
        item: &str,
    ) -> wasmtime::Result<&Arc<crate::agent_program::AgentProgram>> {
        self.may("agent-program", item)?;
        (self.agent_program.as_ref())
            .ok_or_else(|| wasmtime::Error::msg("the agent's program is not given to this plugin"))
    }
}

impl super::horizon::ui::agent_program::Host for State {
    fn own_agent(&mut self) -> wasmtime::Result<Option<super::horizon::ui::agent_program::Agent>> {
        self.may("agent-program", "own-agent")?;
        // (None where no program is given: `start` says so.)
        Ok(self.agent_program.as_ref().map(|program| {
            let own = &program.own;
            let program = own.program.to_string_lossy().into_owned();
            super::horizon::ui::agent_program::Agent {
                name: own.name.clone(),
                command: (std::iter::once(program).chain(own.args.iter().cloned())).collect(),
            }
        }))
    }

    fn platform(&mut self) -> wasmtime::Result<String> {
        self.may("agent-program", "platform")?;
        Ok(crate::agent_program::platform())
    }

    fn mcp_servers(
        &mut self,
    ) -> wasmtime::Result<Vec<super::horizon::ui::agent_program::McpServer>> {
        let program = self.agent_program("mcp-servers")?;
        Ok((program.mcp_servers.iter())
            .map(|server| super::horizon::ui::agent_program::McpServer {
                name: server.name.clone(),
                program: server.program.to_string_lossy().into_owned(),
                args: server.args.clone(),
                trusted_descriptions: server.trusted_descriptions,
            })
            .collect())
    }
}

/// Whether the plugin may `reach`: at once where its manifest does not
/// say it or its person has permitted it, else once they have answered.
/// An error is why it may not.
async fn permitted<T: Send>(
    accessor: &Accessor<T, HasSelf<State>>,
    reach: crate::permits::Reach,
) -> Result<(), String> {
    use crate::permits::Standing;
    let asked = accessor.with(|mut access| {
        let state = access.get();
        let Some(reaching) = &state.permits else {
            return Err("nobody is there to permit this plugin".to_string());
        };
        let standing = (reaching.permits).standing(&reaching.extension, &reaching.declared, &reach);
        match standing {
            Standing::Permitted => Ok(None),
            Standing::Unsaid(why) => Err(why),
            Standing::Unasked => {
                let (answer, answered) = tokio::sync::oneshot::channel();
                state.ask(Asked::Permit(reach, answer));
                Ok(Some(answered))
            }
        }
    })?;
    match asked {
        None => Ok(()),
        // (Whoever shows the plugin asks its person once the poll this
        // was asked in is over.)
        Some(answered) => (answered.await)
            .unwrap_or_else(|_| Err("nobody is there to permit this plugin".to_string())),
    }
}

impl super::horizon::ui::process::Host for State {}

impl<T: Send> super::horizon::ui::process::HostWithStore<T> for HasSelf<State> {
    async fn start(
        accessor: &Accessor<T, Self>,
        name: String,
        command: Vec<String>,
    ) -> wasmtime::Result<Result<Resource<crate::agent_program::AgentProcess>, String>> {
        let program = accessor.with(|mut access| -> wasmtime::Result<_> {
            let state = access.get();
            state.may("process", "start")?;
            Ok(state.agent_program.clone())
        })?;
        let Some(program) = program else {
            return Ok(Err("no program is given to this plugin".to_string()));
        };
        if command.is_empty() {
            return Ok(Err("a command names its program first".to_string()));
        }
        let reach = crate::permits::Reach::Start {
            command: command.clone(),
        };
        if let Err(why) = permitted(accessor, reach).await {
            return Ok(Err(why));
        }
        accessor.with(|mut access| match program.start(&name, &command) {
            Ok(process) => Ok(Ok(access.get().table.push(process)?)),
            Err(error) => Ok(Err(error)),
        })
    }
}

impl super::horizon::ui::network::Host for State {}

impl<T: Send> super::horizon::ui::network::HostWithStore<T> for HasSelf<State> {
    async fn fetch(
        accessor: &Accessor<T, Self>,
        url: String,
    ) -> wasmtime::Result<Result<StreamReader<u8>, String>> {
        use crate::fetch::Fetched;
        let fetcher = accessor.with(|mut access| -> wasmtime::Result<_> {
            let state = access.get();
            state.may("network", "fetch")?;
            Ok((state.permits.as_ref()).map(|reaching| reaching.fetcher.clone()))
        })?;
        let Some(fetcher) = fetcher else {
            return Ok(Err("nobody is there to permit this plugin".to_string()));
        };
        let mut url = url;
        for _ in 0..=crate::fetch::MOST_REDIRECTS {
            // Each host it goes to is permitted, a redirect's too.
            let reach = match crate::permits::Reach::fetch(&url) {
                Ok(reach) => reach,
                Err(why) => return Ok(Err(why)),
            };
            if let Err(why) = permitted(accessor, reach).await {
                return Ok(Err(why));
            }
            let (answer, answered) = tokio::sync::oneshot::channel();
            let (fetching, asked) = (fetcher.clone(), url.clone());
            std::thread::spawn(move || _ = answer.send(fetching(&asked)));
            let fetched = (answered.await).unwrap_or_else(|_| Err(format!("{url}: no answer")));
            match fetched {
                Ok(Fetched::Body(body)) => {
                    return accessor.with(|access| {
                        let body = process_streams::OutputBytes(Some(body));
                        Ok(Ok(StreamReader::new(access, body)?))
                    });
                }
                Ok(Fetched::Moved(to)) => match crate::fetch::moved_to(&url, &to) {
                    Ok(to) => url = to,
                    Err(why) => return Ok(Err(why)),
                },
                Err(why) => return Ok(Err(why)),
            }
        }
        Ok(Err(format!("{url}: too many redirects")))
    }
}

impl super::horizon::ui::process::HostProcess for State {
    fn close(
        &mut self,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&process)?.close();
        Ok(())
    }

    fn drop(
        &mut self,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<()> {
        self.table.delete(process)?;
        Ok(())
    }
}

impl<T: Send> super::horizon::ui::process::HostProcessWithStore<T> for HasSelf<State> {
    fn read(
        mut host: wasmtime::component::Access<'_, T, Self>,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<StreamReader<u8>> {
        let output = host.get().table.get(&process)?.output();
        StreamReader::new(host, process_streams::OutputBytes(output))
    }

    fn write(
        mut host: wasmtime::component::Access<'_, T, Self>,
        process: Resource<crate::agent_program::AgentProcess>,
        data: StreamReader<u8>,
    ) -> wasmtime::Result<()> {
        let input = host.get().table.get(&process)?.input();
        data.pipe(host, process_streams::InputBytes(input))
    }

    async fn superseded(
        accessor: &Accessor<T, Self>,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<bool> {
        accessor.with(|mut access| Ok(access.get().table.get(&process)?.superseded()))
    }
}

impl super::horizon::ui::jobs::Host for State {}

impl super::horizon::ui::jobs::HostJob for State {
    fn new(&mut self) -> wasmtime::Result<Resource<JobHeld>> {
        self.jobs += 1;
        let id = self.jobs;
        self.ask(Asked::JobBegan(id));
        Ok(self.table.push(JobHeld { id })?)
    }

    fn drop(&mut self, job: Resource<JobHeld>) -> wasmtime::Result<()> {
        let held = self.table.delete(job)?;
        self.ask(Asked::JobEnded(held.id));
        Ok(())
    }
}

impl State {
    fn ask_of_session(&mut self, item: &str, ask: SessionAsk) -> wasmtime::Result<()> {
        self.may("session-control", item)?;
        if !self.sessions {
            return Err(wasmtime::Error::msg(
                "the sessions are not given to this plugin",
            ));
        }
        self.ask(Asked::Session(ask));
        Ok(())
    }
}

impl super::horizon::ui::sessions::Host for State {}

impl super::horizon::ui::session_control::Host for State {
    fn show(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("show", SessionAsk::Show(id))
    }

    fn terminate(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("terminate", SessionAsk::Terminate(id))
    }

    fn terminate_with_derived(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session(
            "terminate-with-derived",
            SessionAsk::TerminateWithDerived(id),
        )
    }

    fn open_terminal(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("open-terminal", SessionAsk::OpenTerminal(id))
    }

    fn begin(&mut self, was: String, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("begin", SessionAsk::Begin { was, is: id })
    }
}

impl State {
    pub(super) fn workspace(&self) -> wasmtime::Result<&Arc<WorkspaceFeed>> {
        (self.workspace.as_ref())
            .ok_or_else(|| wasmtime::Error::msg("the workspace is not given to this plugin"))
    }
}

impl super::horizon::ui::keys::Host for State {}

impl<T: Send> super::horizon::ui::keys::HostWithStore<T> for HasSelf<State> {
    fn focused(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(Focus, StreamReader<Focus>)> {
        host.get().may("keys", "focused")?;
        let focus = |page: &horizon_ui::Page| Focus {
            kept: (page.focused_kept().into_iter())
                .map(|(keys, alone)| super::horizon::ui::keys::Kept { keys, alone })
                .collect(),
            typing: page.typing(),
        };
        let none = Focus {
            kept: Vec::new(),
            typing: false,
        };
        follow_laid_out(host, none, focus)
    }
}

impl super::horizon::ui::workspace::Host for State {
    fn set_cursor(&mut self, view: u64, session: Option<String>) -> wasmtime::Result<()> {
        self.may("workspace", "set-cursor")?;
        self.workspace()?;
        let node = self.own(view)?;
        match session.is_some() {
            true => self.cursored.insert(node),
            false => self.cursored.remove(&node),
        };
        self.ask(Asked::SetCursor(node, session));
        Ok(())
    }
}

impl<T: Send> super::horizon::ui::workspace::HostWithStore<T> for HasSelf<State> {
    fn workspace(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(WorkspaceState, StreamReader<WorkspaceState>)> {
        let state = host.get();
        state.may("workspace", "workspace")?;
        let feed = state.workspace()?.clone();
        feed.given(&mut host)
    }
}

impl super::horizon::ui::modal::Host for State {}

impl super::horizon::ui::modal::HostModal for State {
    fn new(&mut self, node: u64) -> wasmtime::Result<Resource<ModalShown>> {
        self.may("modal", "modal")?;
        if !self.modal {
            return Err(wasmtime::Error::msg(
                "a view over the workspace is not given to this plugin",
            ));
        }
        let node = self.own(node)?;
        let there = Arc::new(ModalThere::new(true));
        let shown = ModalShown {
            node,
            there: Arc::downgrade(&there),
        };
        self.ask(Asked::OpenModal(node, there));
        Ok(self.table.push(shown)?)
    }

    fn drop(&mut self, modal: Resource<ModalShown>) -> wasmtime::Result<()> {
        let shown = self.table.delete(modal)?;
        self.ask(Asked::CloseModal(shown.node));
        Ok(())
    }
}

impl<T: Send> super::horizon::ui::modal::HostModalWithStore<T> for HasSelf<State> {
    fn shown(
        mut host: wasmtime::component::Access<'_, T, Self>,
        modal: Resource<ModalShown>,
    ) -> wasmtime::Result<(bool, StreamReader<bool>)> {
        let there = host.get().table.get(&modal)?.there.upgrade();
        // (Whoever would say so having gone, it is not there, and its
        // stream ends.)
        let there = there.unwrap_or_else(|| Arc::new(ModalThere::new(false)));
        there.given(&mut host)
    }
}

impl super::horizon::ui::files::Host for State {
    fn open(&mut self, path: String) -> wasmtime::Result<()> {
        self.ask(Asked::OpenFile(path));
        Ok(())
    }

    fn set_executable(&mut self, path: String) -> wasmtime::Result<Result<(), String>> {
        Ok(executable(&self.writable, std::path::Path::new(&path)))
    }
}

/// Makes the file at `path` one that can be run, by whoever can read it,
/// where it is in one of `writable`.
fn executable(writable: &[std::path::PathBuf], path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let file = path.canonicalize().map_err(|error| said(&error))?;
    let lent = (writable.iter())
        .filter_map(|directory| directory.canonicalize().ok())
        .any(|directory| file.starts_with(directory));
    if !lent || !file.is_file() {
        return Err(said(&"not a file in a directory lent to write in"));
    }
    let mut permissions = std::fs::metadata(&file)
        .map_err(|error| said(&error))?
        .permissions();
    let mode = permissions.mode();
    permissions.set_mode(mode | ((mode & 0o444) >> 2));
    std::fs::set_permissions(&file, permissions).map_err(|error| said(&error))
}

impl super::finder_imports::horizon::ui::finder::Host for State {}

impl<T: Send> super::finder_imports::horizon::ui::finder::HostWithStore<T> for HasSelf<State> {
    async fn list_files(
        accessor: &Accessor<T, Self>,
        session_id: String,
    ) -> wasmtime::Result<Result<super::finder_imports::horizon::ui::finder::Listing, String>> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        accessor.with(|mut access| -> wasmtime::Result<()> {
            let state = access.get();
            state.may("finder", "list-files")?;
            state.ask(Asked::ListFiles(session_id, answer));
            Ok(())
        })?;
        // (Whoever shows the plugin answers once the poll this was asked
        // in is over.)
        let listed = match answered.await {
            Ok(Ok(listed)) => listed,
            Ok(Err(error)) => return Ok(Err(error)),
            Err(_) => return Ok(Err("the finder is not given to this plugin".to_string())),
        };
        let FinderListing {
            directory,
            items,
            stopped,
        } = listed;
        let items = accessor
            .with(|access| StreamReader::new(access, finder::Batches::of(items, stopped)))?;
        Ok(Ok(super::finder_imports::horizon::ui::finder::Listing {
            directory,
            items,
        }))
    }

    async fn read_file(
        accessor: &Accessor<T, Self>,
        session_id: String,
        path: String,
        most: u64,
    ) -> wasmtime::Result<Result<Vec<u8>, super::finder_imports::horizon::ui::finder::Unread>> {
        use super::finder_imports::horizon::ui::finder::Unread;

        let (answer, answered) = tokio::sync::oneshot::channel();
        accessor.with(|mut access| -> wasmtime::Result<()> {
            let state = access.get();
            state.may("finder", "read-file")?;
            state.ask(Asked::ReadFile(session_id, path, most, answer));
            Ok(())
        })?;
        Ok(match answered.await {
            Ok(Ok(bytes)) => Ok(bytes),
            Ok(Err(FinderUnread::TooLarge(size))) => Err(Unread::TooLarge(size)),
            Ok(Err(FinderUnread::Refused(why))) => Err(Unread::Refused(why)),
            Err(_) => Err(Unread::Refused(
                "the finder is not given to this plugin".to_string(),
            )),
        })
    }
}

/// How many times a watched file has changed and sat still, or why it
/// cannot be watched: a state of the host's (`files.changes`).
type Changes = Result<u64, String>;

impl<T: Send> super::horizon::ui::files::HostWithStore<T> for HasSelf<State> {
    fn changes(
        mut host: wasmtime::component::Access<'_, T, Self>,
        path: String,
    ) -> wasmtime::Result<(Changes, StreamReader<Changes>)> {
        // (The watch is the stream's, and ends as it is let go of.)
        let feed = Arc::new(crate::host_state::Feed::new(Ok(0)));
        let (told, settled) = (feed.clone(), std::sync::atomic::AtomicU64::new(0));
        let watched = crate::watch::settles(PathBuf::from(path), move || {
            told.set(Ok(settled.fetch_add(1, Ordering::Relaxed) + 1));
        });
        match watched {
            Some(watched) => feed.given_holding(&mut host, watched),
            None => {
                feed.set(Err("the file cannot be watched".to_string()));
                feed.given(&mut host)
            }
        }
    }
}

impl super::horizon::ui::files::HostFile for State {
    fn path(&mut self, file: Resource<File>) -> wasmtime::Result<String> {
        Ok(self.table.get(&file)?.0.to_string_lossy().into_owned())
    }

    fn drop(&mut self, file: Resource<File>) -> wasmtime::Result<()> {
        self.table.delete(file)?;
        Ok(())
    }
}

impl super::horizon::ui::files::HostWorkingDirectory for State {
    fn path(&mut self, directory: Resource<WorkingDirectory>) -> wasmtime::Result<String> {
        Ok(self.table.get(&directory)?.0.to_string_lossy().into_owned())
    }

    fn drop(&mut self, directory: Resource<WorkingDirectory>) -> wasmtime::Result<()> {
        self.table.delete(directory)?;
        Ok(())
    }
}

impl State {
    /// `path`, as a file the plugin may be given.
    pub fn file(&mut self, path: PathBuf) -> wasmtime::Result<Resource<File>> {
        Ok(self.table.push(File(path))?)
    }

    /// `path`, as where a pane was asked for.
    pub fn working_directory(
        &mut self,
        path: PathBuf,
    ) -> wasmtime::Result<Resource<WorkingDirectory>> {
        Ok(self.table.push(WorkingDirectory(path))?)
    }
}
