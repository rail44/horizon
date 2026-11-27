//! The shell's agent runtime over real `horizon-agent-acp` processes, one
//! per build (`docs/agent-sessions-on-demand-design.md`, board #117): the
//! binary is a copy the test replaces, as a rebuild replaces it, and a
//! provider whose key is unset answers with the session's fallback.
//!
//! The binary is the root workspace's: build it there first
//! (`cargo build --workspace`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use horizon_shell_runtime::{AgentAcpHandle, AgentProgram, AgentUpdate, AttachmentState};
use horizon_wire::SessionId;

/// The test's agent processes: this process's children run from `program`.
fn agents_of(program: &Path) -> Vec<u32> {
    let own = std::process::id();
    let listed = Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=", "-o", "ppid=", "-o", "args="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid: u32 = words.next()?.parse().ok()?;
            let parent: u32 = words.next()?.parse().ok()?;
            let command = words.collect::<Vec<_>>().join(" ");
            (parent == own && command.contains(&*program.to_string_lossy())).then_some(pid)
        })
        .collect()
}

fn until(what: &str, met: impl Fn() -> bool) {
    let started = Instant::now();
    while !met() {
        assert!(started.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for the session's attachment to be ready.
fn ready(events: &mut tokio::sync::mpsc::Receiver<AgentUpdate>) {
    let started = Instant::now();
    loop {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the session to be ready"
        );
        match events.try_recv() {
            Ok(AgentUpdate::State(AttachmentState::Ready)) => return,
            Ok(AgentUpdate::State(AttachmentState::Failed(error))) => panic!("{error}"),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Puts a copy of `built` at `program` as a rebuild does: a new file in
/// its place.
fn install(built: &Path, program: &Path) {
    let fresh = program.with_extension("new");
    std::fs::copy(built, &fresh).expect("copy the agent");
    std::fs::rename(&fresh, program).expect("put the agent in place");
}

/// The test's directory, removed with it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_rebuilt_agent_takes_the_new_sessions_and_the_older_one_ends() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
    let built = root.join("target/debug/horizon-agent-acp");
    assert!(
        built.is_file(),
        "no {}: run `cargo build --workspace` first",
        built.display()
    );
    let scratch = Scratch(std::env::temp_dir().join(format!("hzab-{}", std::process::id())));
    let dir = scratch.0.as_path();
    let work = dir.join("work");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let program: PathBuf = dir.join("bin").join("horizon-agent-acp");
    install(&built, &program);
    std::fs::write(
        dir.join("config.toml"),
        "default_model = { provider = \"offline\", model = \"offline-model\" }\n\n\
         [[providers]]\nname = \"offline\"\nvendor = \"openai\"\n\
         api_key_env = \"HORIZON_TEST_UNSET_KEY\"\nbase_url = \"http://127.0.0.1:9/v1\"\n",
    )
    .unwrap();
    // The agents read their places from the environment they inherit; this
    // test is the only one in its process.
    unsafe {
        std::env::set_var("HORIZON_CONFIG", dir.join("config.toml"));
        std::env::set_var("HORIZON_AGENT_SESSIONS_DIR", dir.join("sessions"));
        std::env::set_var("HORIZON_AGENT_STATE_DB", dir.join("state.duckdb"));
        std::env::set_var("XDG_DATA_HOME", dir.join("data"));
        std::env::set_var("HORIZON_LOGD_SOCKET", dir.join("logd.sock"));
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_SYSTEM", "/dev/null");
        std::env::set_var("HORIZON_AGENT_TEST_NO_CHECKPOINTS", "1");
        std::env::remove_var("HORIZON_TEST_UNSET_KEY");
    }
    let (runtime, _news) = AgentAcpHandle::start(
        AgentProgram {
            program: program.clone(),
            args: Vec::new(),
            mcp_servers: Vec::new(),
        },
        &dir.join("control.sock"),
        &dir.join("agent.log"),
    );

    let mut older_session = runtime.start_session(SessionId::new(), Some(work.clone()));
    let mut older_events = older_session.take_events();
    ready(&mut older_events);
    until("one agent", || agents_of(&program).len() == 1);
    let older_agent = agents_of(&program)[0];
    // A second session on it, whose pane is closed: it goes on running.
    let mut unshown = runtime.start_session(SessionId::new(), Some(work.clone()));
    let mut unshown_events = unshown.take_events();
    ready(&mut unshown_events);
    let unshown_id = unshown.session_id();
    drop(unshown_events);
    drop(unshown);
    let rested = |session: SessionId| {
        let log = dir
            .join("sessions")
            .join(format!("{}.jsonl", session.as_uuid()));
        std::fs::read_to_string(log).is_ok_and(|text| text.contains("\"Suspended\""))
    };

    // A rebuild: the next session starts on a process of the new build,
    // and the older one goes on while a pane is on its session.
    install(&built, &program);
    let mut newer_session = runtime.start_session(SessionId::new(), Some(work.clone()));
    let mut newer_events = newer_session.take_events();
    ready(&mut newer_events);
    until("an agent per build", || agents_of(&program).len() == 2);
    // The session no pane shows rests; the one shown keeps the older agent.
    until("the unshown session to rest", || rested(unshown_id));
    std::thread::sleep(Duration::from_millis(1000));
    assert!(
        agents_of(&program).contains(&older_agent),
        "a session shown keeps the older agent"
    );

    // The pane lets go: the older agent rests the session and ends.
    drop(older_events);
    drop(older_session);
    until("the older agent to end", || {
        !agents_of(&program).contains(&older_agent)
    });
    assert_eq!(agents_of(&program).len(), 1, "the newer agent goes on");

    runtime.stop_and_wait();
    drop(newer_events);
    drop(newer_session);
}
