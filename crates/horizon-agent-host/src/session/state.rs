//! Process-lifetime session state: the shared [`AgentHostState`] every
//! connection and every session thread works through, and the per-session
//! [`SessionEntry`] its registry holds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::Sender;

use horizon_agent::config::AgentConfig;
use horizon_agent::contract::{Command, ProviderId, SessionId};
use horizon_agent::persistence::event_log::WriterHandle;
use horizon_agent::persistence::projection::duckdb::Projection;
use horizon_agent::registry::ProviderRegistry;
use horizon_agent::roles::RoleId;
use tokio::sync::{Notify, watch};

use crate::worktree::WorktreeInfo;

pub(super) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Process-lifetime state, built once in `main` and shared (via `Arc`) by
/// every connection the agent process ever serves, and by every session
/// thread regardless of which (if any) connection is currently live.
/// A copy of a requester's grants for a `task` child it is about to spawn.
#[derive(Default)]
pub(crate) struct TaskSeed {
    pub(crate) filesystem_grants: Vec<horizon_sandbox::FilesystemGrant>,
    pub(crate) domains: Vec<String>,
}

/// One provider's models in the `model` option.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelGroup {
    pub provider: String,
    pub models: Vec<String>,
}

pub struct AgentHostState {
    /// The live provider registry, behind a `Mutex` so a `Reload Config`
    /// can rebuild it in place (see [`Self::reload_provider_config`])
    /// without the process starting again. Read at session-spawn time
    /// (see `run`/`spawn`/`resume`); a running session keeps its spawn-time
    /// config for its whole lifetime, so a swap takes effect for the next
    /// session, not a running turn.
    pub(super) lifecycle: Mutex<()>,
    /// Sessions sent `Command::Suspend` whose threads have not ended yet:
    /// their thread-exit cleanup keeps an owned worktree for the resume.
    suspending: Mutex<std::collections::HashSet<SessionId>>,
    pub(crate) providers: Mutex<ProviderRegistry>,
    /// Same swap story as `providers`: `[[providers]]`'s `base_url` is read at
    /// spawn time for the enforcing judge (see `run_session`), so a live
    /// reload updates it for new sessions.
    pub(crate) agent_config: Mutex<AgentConfig>,
    /// `None` until [`Self::set_writer`] runs (or forever, if the event log
    /// couldn't be opened -- sessions still run, just without persistence,
    /// the same graceful degrade the deleted in-process agent runtime had).
    /// A `Mutex` rather than a plain field
    /// because the agent process starts serving its one stdio connection
    /// *before* the event log is opened: [`crate::startup::spawn_resume_task`]
    /// opens it afterwards, on the resume task, so this is filled in once
    /// that finishes, after the state already exists as an `Arc` the
    /// connection holds (`crates/horizon-agent-acp/src/main.rs`).
    writer: Mutex<Option<WriterHandle>>,
    pub(super) sessions: Mutex<HashMap<SessionId, SessionEntry>>,
    /// The MCP servers each session's client named for it, kept running
    /// for the session's life (`crate::mcp`).
    mcp: Mutex<HashMap<SessionId, Arc<crate::mcp::McpServers>>>,
    /// The instructions each session's client gave it at `session/new`
    /// (ACP's `systemPrompt`), for its start to hand the provider.
    instructions: Mutex<HashMap<SessionId, String>>,
    /// The sessions whose client chose, at `session/new`, built-in tools
    /// that change nothing, until they start.
    read_only_tools: Mutex<std::collections::HashSet<SessionId>>,
    pub(super) agent_subscribers: super::attachment::Streams,
    /// In-process observers of a session's `contract::Event` stream,
    /// installed alongside (never instead of) the client-facing
    /// [`AgentSubscribers`] above -- see [`super::subscription`], which owns
    /// this map's whole vocabulary.
    pub(super) session_subscriptions: super::subscription::SessionSubscriptions,
    /// The control plane of the shell that started this process, which
    /// `workspace_snapshot` asks (`HORIZON_SOCKET`).
    control_socket: Option<std::path::PathBuf>,
    /// The models each provider with a key lists, as the `model` option
    /// offers them; attachments follow it.
    model_catalog: watch::Sender<Arc<Vec<ModelGroup>>>,
    /// Told when the configuration was read again, so the catalog is too.
    config_changed: Notify,
    /// Flips once (see [`Self::mark_resume_ready`]) after
    /// [`super::resume::settle_persisted_sessions`] finishes populating `sessions` from the
    /// log. `session/list` and `session/resume` must not answer while
    /// this is still false -- see [`Self::wait_until_resume_ready`] -- or a
    /// (re)connecting client would see a partial (or, right after bind,
    /// completely empty) view of sessions that genuinely exist.
    /// `initialize` never checks this: it doesn't depend on session state
    /// at all, which is the whole point of binding first (see `main`).
    resume_ready: AtomicBool,
    resume_notify: Notify,
    /// The locks of the sessions whose threads run in this process
    /// (`super::lock`).
    session_locks: Mutex<HashMap<SessionId, super::lock::SessionLock>>,
    /// A newer build's process has replaced this one (`super::retire`).
    pub(super) retiring: std::sync::atomic::AtomicBool,
    /// The sessions a pane shows, as the client last said while retiring.
    pub(super) shown_while_retiring: Mutex<std::collections::HashSet<SessionId>>,
    /// Horizon's single config file's host-resolved path (`main`'s
    /// `horizon_config::resolved_path()` call), which a provider reload
    /// reads again. `None` means the same thing it means for
    /// `horizon_config::resolved_path`: no `HOME`/`XDG_CONFIG_HOME` to fall
    /// back to.
    pub(super) config_path: Option<PathBuf>,
    /// Validated `[[grants.project]]` entries from the same config load
    /// (`main`'s `horizon_config::project_grants` call) --
    /// `docs/containment-denial-narrow-grants-design.md`'s 2026-07-26
    /// decision. Threaded through here rather than re-read from
    /// `horizon_config::load()` at each session spawn for the same reason
    /// `config_path` is: one config load per process, and this crate's own
    /// tests must never observe the developer's real `~/.config/horizon/
    /// config.toml` (`horizon_config`'s `#[cfg(test)]` gate is that crate's
    /// own, and does not apply to test binaries here). Empty at every test
    /// construction site.
    pub(super) project_grants: Vec<horizon_config::ProjectGrant>,
    /// Validated `trusted_projects` entries from the same config load
    /// (`main`'s `horizon_config::trusted_projects` call) -- the
    /// repository-trust gate. A session whose
    /// project root is not in this list gets embedded skills only and no
    /// `AGENTS.md`/`CLAUDE.md` instructions; behavioral defense (sandbox,
    /// approval) is unaffected. Same lifecycle as `project_grants`:
    /// startup-only, refreshed when the agent's process starts again, not
    /// live-reloadable. Empty at every test construction site.
    pub(super) trusted_projects: Vec<std::path::PathBuf>,
    /// What a `task` child starts with of its requester's authority, left
    /// by the requester's host just before it spawns the child and taken
    /// once when the child's environment is first prepared
    /// (`docs/agent-subagent-design.md` decision 12).
    pub(crate) task_seeds: Mutex<HashMap<SessionId, TaskSeed>>,
    /// Whether sessions' files are recorded at settled positions and a fork
    /// gets a worktree of its own from them (`crate::checkpoint`). Off
    /// unless [`Self::with_checkpoints`] turns it on: only the agent process's own
    /// startup does, so a test's sessions leave the repository it runs in
    /// alone.
    checkpoints: bool,
}

impl AgentHostState {
    pub fn new(
        providers: ProviderRegistry,
        agent_config: AgentConfig,
        writer: Option<WriterHandle>,
        config_path: Option<PathBuf>,
        project_grants: Vec<horizon_config::ProjectGrant>,
        trusted_projects: Vec<std::path::PathBuf>,
    ) -> Self {
        Self {
            lifecycle: Mutex::new(()),
            checkpoints: false,
            suspending: Mutex::new(std::collections::HashSet::new()),
            providers: Mutex::new(providers),
            agent_config: Mutex::new(agent_config),
            writer: Mutex::new(writer),
            sessions: Mutex::new(HashMap::new()),
            mcp: Mutex::new(HashMap::new()),
            instructions: Mutex::new(HashMap::new()),
            read_only_tools: Mutex::new(Default::default()),
            agent_subscribers: Mutex::new(HashMap::new()),
            task_seeds: Mutex::new(HashMap::new()),
            session_subscriptions: Mutex::new(HashMap::new()),
            control_socket: None,
            model_catalog: watch::Sender::new(Arc::default()),
            config_changed: Notify::new(),
            resume_ready: AtomicBool::new(false),
            resume_notify: Notify::new(),
            session_locks: Mutex::new(HashMap::new()),
            retiring: std::sync::atomic::AtomicBool::new(false),
            shown_while_retiring: Mutex::new(Default::default()),
            config_path,
            project_grants,
            trusted_projects,
        }
    }

    /// Keeps the MCP servers `session_id`'s client named for it, for the
    /// session to be handed their tools when it starts.
    pub fn hand_mcp(&self, session_id: SessionId, servers: crate::mcp::McpServers) {
        lock_unpoisoned(&self.mcp).insert(session_id, Arc::new(servers));
    }

    /// Whether `session_id` has MCP servers its client named.
    pub fn has_mcp(&self, session_id: SessionId) -> bool {
        lock_unpoisoned(&self.mcp).contains_key(&session_id)
    }

    /// The tools `session_id`'s MCP servers offer.
    pub(crate) fn session_tools(
        &self,
        session_id: SessionId,
    ) -> Vec<horizon_agent::tools::SessionTool> {
        lock_unpoisoned(&self.mcp)
            .get(&session_id)
            .map(|servers| servers.tools())
            .unwrap_or_default()
    }

    /// Stops `session_id`'s MCP servers, as its session ends.
    pub(crate) fn drop_mcp(&self, session_id: SessionId) {
        let servers = lock_unpoisoned(&self.mcp).remove(&session_id);
        drop(servers);
        lock_unpoisoned(&self.instructions).remove(&session_id);
        lock_unpoisoned(&self.read_only_tools).remove(&session_id);
    }

    /// `session_id`'s client chose built-in tools that change nothing.
    pub(crate) fn choose_read_only_tools(&self, session_id: SessionId) {
        lock_unpoisoned(&self.read_only_tools).insert(session_id);
    }

    /// Whether `session_id`'s client chose, at `session/new`, built-in
    /// tools that change nothing.
    pub(crate) fn chose_read_only_tools(&self, session_id: SessionId) -> bool {
        lock_unpoisoned(&self.read_only_tools).contains(&session_id)
    }

    /// Keeps the instructions `session_id`'s client gave it, for its start.
    pub(crate) fn give_instructions(&self, session_id: SessionId, text: String) {
        lock_unpoisoned(&self.instructions).insert(session_id, text);
    }

    /// The instructions `session_id`'s client gave it at `session/new`.
    pub(crate) fn session_instructions(&self, session_id: SessionId) -> Option<String> {
        lock_unpoisoned(&self.instructions)
            .get(&session_id)
            .cloned()
    }

    /// The packages a session runs with: these, with the tools its MCP
    /// servers offer.
    pub(crate) fn session_packages(
        &self,
        session_id: SessionId,
    ) -> horizon_agent::packages::Packages {
        self.packages()
            .with_session_tools(self.session_tools(session_id))
    }

    /// Ends `session_id`'s thread without ending the session
    /// (`Command::Suspend`): it is not resumed at startup, keeps any
    /// worktree it owns, and `resume_session` brings it back. `false` when
    /// no live session has that id.
    pub fn suspend_session(&self, session_id: SessionId) -> bool {
        lock_unpoisoned(&self.suspending).insert(session_id);
        let sent = self.send_command(session_id, Command::Suspend);
        if !sent {
            lock_unpoisoned(&self.suspending).remove(&session_id);
        }
        sent
    }

    /// Whether `session_id`'s thread is ending on a suspend, clearing the
    /// mark. Called once by the thread's own exit cleanup.
    pub(super) fn take_suspending(&self, session_id: SessionId) -> bool {
        lock_unpoisoned(&self.suspending).remove(&session_id)
    }

    /// The control plane `workspace_snapshot` asks.
    pub fn with_control_socket(mut self, socket: std::path::PathBuf) -> Self {
        self.control_socket = Some(socket);
        self
    }

    pub(crate) fn control_socket(&self) -> Option<&std::path::Path> {
        self.control_socket.as_deref()
    }

    pub fn with_checkpoints(mut self, on: bool) -> Self {
        self.checkpoints = on;
        self
    }

    pub(crate) fn checkpoints(&self) -> bool {
        self.checkpoints
    }

    /// What packages add to the agent (`Extensions::packages`).
    pub(crate) fn packages(&self) -> horizon_agent::packages::Packages {
        lock_unpoisoned(&self.agent_config).rig.packages.clone()
    }

    /// The provider a session starts with when none is named.
    pub fn default_provider_id(&self) -> Result<ProviderId, String> {
        self.providers
            .lock()
            .map(|providers| providers.default_provider_id())
            .map_err(|error| error.to_string())
    }

    /// The directory of the session logs.
    pub fn sessions_dir(&self) -> PathBuf {
        lock_unpoisoned(&self.agent_config)
            .persistence
            .sessions_dir
            .clone()
    }

    /// Writes the session logs to `dir` from now on (a test's own).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_sessions_dir(&self, dir: PathBuf) {
        lock_unpoisoned(&self.agent_config).persistence.sessions_dir = dir;
    }

    /// The projection of the session logs the recall tools query, when
    /// one is configured.
    pub(crate) fn projection(&self) -> Option<Projection> {
        let config = lock_unpoisoned(&self.agent_config);
        let persistence = &config.persistence;
        persistence
            .duckdb_path
            .as_ref()
            .map(|db| Projection::new(&persistence.sessions_dir, db))
    }

    /// Takes `session_id`'s lock for its thread in this process; an error
    /// when another process holds it. Held already here: nothing to do.
    pub(crate) fn hold_session_lock(&self, session_id: SessionId) -> Result<(), String> {
        let mut locks = lock_unpoisoned(&self.session_locks);
        if locks.contains_key(&session_id) {
            return Ok(());
        }
        let taken = super::lock::take(&self.sessions_dir(), session_id)
            .map_err(|not| not.message(session_id))?;
        locks.insert(session_id, taken);
        Ok(())
    }

    /// Lets go of `session_id`'s lock, as its thread ends.
    pub(crate) fn release_session_lock(&self, session_id: SessionId) {
        lock_unpoisoned(&self.session_locks).remove(&session_id);
    }

    pub fn writer(&self) -> Option<WriterHandle> {
        self.writer.lock().unwrap().clone()
    }

    /// Re-reads `[[providers]]` from the config file at [`Self::config_path`] and
    /// rebuilds both the provider registry and the agent config in place, so
    /// a `Reload Config` can push a model/base-URL change to the running agent process
    /// without the process starting again. A read/parse error
    /// leaves the previous registry untouched and is returned to the caller;
    /// a missing file resolves to built-in defaults, the same outcome
    /// `Reload Config`'s UI-side `horizon_config::reload` already yields for
    /// `[theme]`/`[keybindings]`. The swap takes effect for the *next* session
    /// -- a running session keeps its current `RigAgentConfig` until an
    /// explicit model switch resolves the newly loaded catalog.
    /// The configuration file the providers are read from, when there is
    /// one.
    pub(crate) fn config_path(&self) -> Option<&std::path::Path> {
        self.config_path.as_deref()
    }

    /// The model catalog as it is now, and as it changes.
    pub(crate) fn model_catalog(&self) -> watch::Receiver<Arc<Vec<ModelGroup>>> {
        self.model_catalog.subscribe()
    }

    /// Asks each provider with a key for its models, and puts what they
    /// list in the catalog. A provider that lists nothing is left out.
    pub(crate) async fn refresh_model_catalog(&self) {
        let entries: Vec<_> = {
            let config = lock_unpoisoned(&self.agent_config);
            (config.providers.entries.iter())
                .filter(|entry| entry.api_key_present)
                .cloned()
                .collect()
        };
        let mut groups = Vec::new();
        for entry in entries {
            let models = entry.list_model_ids().await;
            if !models.is_empty() {
                groups.push(ModelGroup {
                    provider: entry.name.clone(),
                    models,
                });
            }
        }
        self.model_catalog.send_if_modified(|catalog| {
            let changed = **catalog != groups;
            if changed {
                *catalog = Arc::new(groups);
            }
            changed
        });
    }

    /// Keeps the model catalog: filled now, and again whenever the
    /// configuration is read again.
    pub async fn keep_model_catalog(self: Arc<Self>) {
        loop {
            self.refresh_model_catalog().await;
            self.config_changed.notified().await;
        }
    }

    pub(crate) fn reload_provider_config(&self) -> Result<(), String> {
        let raw = horizon_config::reload_from_path(self.config_path.as_deref())?;
        let mut new_agent_config = crate::providers::agent_config(&raw);
        new_agent_config.rig.packages = self.packages();
        let new_providers = ProviderRegistry::builtin_with_config(new_agent_config.clone());
        *lock_unpoisoned(&self.agent_config) = new_agent_config;
        *lock_unpoisoned(&self.providers) = new_providers;
        self.config_changed.notify_one();
        Ok(())
    }

    pub fn set_writer(&self, writer: Option<WriterHandle>) {
        *self.writer.lock().unwrap() = writer;
    }

    /// Called exactly once, after [`super::resume::settle_persisted_sessions`] returns --
    /// see `main`'s startup sequencing.
    pub(crate) fn mark_resume_ready(&self) {
        self.resume_ready.store(true, Ordering::SeqCst);
        self.resume_notify.notify_waiters();
    }

    /// Blocks (async, so it only ever parks the task the ACP handler
    /// spawned for this request -- see `crate::hub`) until
    /// [`Self::mark_resume_ready`] has run. Builds the `Notified` future
    /// before re-checking the flag, per `tokio::sync::Notify`'s documented
    /// pattern for "wait for a one-time event without a missed-wakeup race"
    /// -- otherwise a `mark_resume_ready` landing between the flag check and
    /// the `.await` would never be observed.
    pub(crate) async fn wait_until_resume_ready(&self) {
        loop {
            let notified = self.resume_notify.notified();
            if self.resume_ready.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }

    /// `(directory, owns_worktree)` for `session_id`'s current state, if it's
    /// a session this process still hosts live. `None` for an unknown/foreign
    /// id (a terminal isn't tracked in this map at all, or the session has
    /// already ended).
    pub fn session_directory(&self, session_id: SessionId) -> Option<(PathBuf, bool)> {
        let sessions = self.sessions.lock().unwrap();
        let entry = sessions.get(&session_id)?;
        match &entry.worktree {
            Some(worktree) => Some((worktree.path.clone(), true)),
            None => entry.workspace_root.clone().map(|root| (root, false)),
        }
    }

    /// Returns whether `session_id` is currently live in this host's
    /// registry. Used by the wake subscriber's actions to detect when a keeper
    /// session has finished (the entry is removed from `sessions` when the
    /// session thread exits).
    pub fn session_exists(&self, session_id: SessionId) -> bool {
        self.sessions.lock().unwrap().contains_key(&session_id)
    }

    /// Installs a dummy `SessionEntry` for `session_id` so `session_exists`
    /// returns true. Test-only — used by the wake action's done-future tests to
    /// simulate a live session without spawning a real one. Returns the
    /// `inbound` channel's receiver so tests that exercise `send_command` (e.g.
    /// the resume-path wake test) can keep it alive; tests that don't call
    /// `send_command` can drop it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn install_test_session(
        &self,
        session_id: SessionId,
    ) -> crossbeam_channel::Receiver<Command> {
        let (inbound_tx, inbound_rx) = crossbeam_channel::unbounded::<Command>();
        let (replay_tx, _replay_rx) =
            crossbeam_channel::unbounded::<crate::session::attachment::AttachRequest>();
        self.sessions.lock().unwrap().insert(
            session_id,
            SessionEntry {
                provider_id: ProviderId("builtin.agent.rig".to_string()),
                role_id: None,
                model: None,
                selection: None,
                reasoning: None,
                title: None,
                title_asked: false,
                inbound: inbound_tx,
                replay: replay_tx,
                parent_session_id: None,
                spawn_source_session_id: None,
                workspace_root: None,
                worktree: None,
            },
        );
        inbound_rx
    }

    /// Routes a `Command` to `session_id`'s thread, reporting whether there
    /// was a live session to route it to. A caller decides what a miss
    /// means: [`super::exploration::AgentHostExplorationHost::terminate`]
    /// deliberately ignores one -- a task session that already
    /// ended on its own needs no shutdown.
    pub fn send_command(&self, session_id: SessionId, command: Command) -> bool {
        let sender = self
            .sessions
            .lock()
            .unwrap()
            .get(&session_id)
            .map(|entry| entry.inbound.clone());
        match sender {
            Some(sender) => sender.send(command).is_ok(),
            None => false,
        }
    }
}

pub(super) struct SessionEntry {
    pub(super) provider_id: ProviderId,
    /// Mirrors `provider_id` -- surfaced in `session_list` summaries
    /// ([`super::connection::Connection::session_list`]) the same way.
    pub(super) role_id: Option<RoleId>,
    /// This session's resolved model id, computed once at spawn time (see
    /// [`super::spawn::spawn_session_thread`]) via [`ProviderRegistry::resolved_model`] --
    /// the same role-adjusted resolution `run_session`'s own
    /// `providers.start_session` call performs, just without waiting on it.
    /// Retained for the whole session lifetime so a later `session_load`
    /// (`attachment::capture`) can re-announce it to a (re)attaching
    /// client -- see `docs/agent-output-ui-amendment.md`'s dated model-chip
    /// addendum.
    pub(super) model: Option<String>,
    /// The last applied selection (provider name + the model the caller
    /// asked for), if any -- the display label `AgentWireEvent::
    /// SessionSelection` re-announces on a (re)attach, so the composer model
    /// chip keeps reading the provider name plus the model the caller asked
    /// for beside the resolved id `model` above carries. `None` until the first switch, or when the
    /// spawn-time provider has no config entry (e.g. the mock provider).
    pub(super) selection: Option<horizon_agent::hosting::ModelSelection>,
    /// The session's reasoning level and the levels its model takes, as the
    /// provider last announced them (`AgentWireEvent::SessionReasoning`),
    /// re-announced on a (re)attach. `None` for a provider that announces
    /// none (the mock provider).
    pub(super) reasoning: Option<horizon_agent::hosting::ReasoningSelection>,
    /// The session's title (`Event::SessionTitled`), once it has one.
    pub(super) title: Option<String>,
    /// Whether the small model was asked for the title, so it is asked
    /// once.
    pub(super) title_asked: bool,
    pub(super) inbound: Sender<Command>,
    /// Requests an atomic history/live handoff from the session owner.
    /// The reply owns the subscription, so abandoning it revokes delivery.
    pub(super) replay: Sender<crate::session::attachment::AttachRequest>,
    /// The session this one derives from -- `Some` for a session that
    /// entered a worktree after being spawned from another pane, a restored
    /// session whose persisted context carries the edge, or a board review
    /// session spawned from its caller (`docs/session-relationship-design.md`
    /// decision 2). Surfaced
    /// additively as `SessionSummary.parent_session_id` by
    /// [`super::connection::Connection::session_list`].
    pub(super) parent_session_id: Option<SessionId>,
    /// The pane/session this session was spawned from
    /// (`SessionNew.spawn_source_session_id`; for a restored session, its
    /// persisted parent or, before activation, its persisted
    /// `session_context.spawn_source_session_id`). Becomes `parent_session_id` when the session
    /// enters a worktree through environment activation.
    pub(super) spawn_source_session_id: Option<SessionId>,
    /// The directory this session's file tools are actually confined to --
    /// its own worktree path if `worktree.is_some()`, else whatever
    /// `SessionNew.workspace_root` carried. Read by [`AgentHostState::
    /// session_directory`].
    pub(super) workspace_root: Option<PathBuf>,
    /// This session's own worktree, entered through environment activation
    /// or re-adopted on restore -- `None` for a session working in the
    /// directory it started in. Removed (if clean) when the
    /// session ends, see [`super::spawn::spawn_session_thread`]'s thread body.
    pub(super) worktree: Option<WorktreeInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_support::state_with_rig_config;
    use crossbeam_channel::unbounded;

    /// An id this host has never hosted (or has already ended) reports no
    /// directory.
    #[test]
    fn session_directory_is_none_for_an_unknown_session() {
        let state = state_with_rig_config(true, "test-model");
        assert_eq!(state.session_directory(SessionId::new()), None);
    }

    /// A session without a worktree reports its own `workspace_root` and
    /// `false` (not an owned worktree).
    #[test]
    fn session_directory_reports_the_plain_workspace_root_when_not_isolated() {
        let state = state_with_rig_config(true, "test-model");
        let session_id = SessionId::new();
        let (inbound_tx, _inbound_rx) = unbounded::<Command>();
        let (replay_tx, _replay_rx) = unbounded::<crate::session::attachment::AttachRequest>();
        let root = std::path::PathBuf::from("/tmp/plain-root");
        state.sessions.lock().unwrap().insert(
            session_id,
            SessionEntry {
                provider_id: ProviderId("builtin.agent.rig".to_string()),
                role_id: None,
                model: None,
                selection: None,
                reasoning: None,
                title: None,
                title_asked: false,
                inbound: inbound_tx,
                replay: replay_tx,
                parent_session_id: None,
                spawn_source_session_id: None,
                workspace_root: Some(root.clone()),
                worktree: None,
            },
        );

        assert_eq!(state.session_directory(session_id), Some((root, false)));
    }

    /// A session that owns a worktree reports the worktree path and `true`.
    #[test]
    fn session_directory_reports_an_owned_worktree() {
        let state = state_with_rig_config(true, "test-model");
        let session_id = SessionId::new();
        let (inbound_tx, _inbound_rx) = unbounded::<Command>();
        let (replay_tx, _replay_rx) = unbounded::<crate::session::attachment::AttachRequest>();
        let info = WorktreeInfo {
            repo_root: std::path::PathBuf::from("/tmp/repo"),
            path: std::path::PathBuf::from("/tmp/repo/.horizon/worktrees/abcd1234"),
            branch: "horizon/abcd1234".to_string(),
            base: "base".to_string(),
        };
        state.sessions.lock().unwrap().insert(
            session_id,
            SessionEntry {
                provider_id: ProviderId("builtin.agent.rig".to_string()),
                role_id: None,
                model: None,
                selection: None,
                reasoning: None,
                title: None,
                title_asked: false,
                inbound: inbound_tx,
                replay: replay_tx,
                parent_session_id: None,
                spawn_source_session_id: None,
                workspace_root: Some(info.path.clone()),
                worktree: Some(info.clone()),
            },
        );

        assert_eq!(state.session_directory(session_id), Some((info.path, true)));
    }
}
