//! A shell on a PTY with Horizon's terminal core between it and a view, in
//! the test's own process: what `horizon-terminald` does
//! (`crates/horizon-terminald/src/terminal.rs`), without the daemon.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::thread;

use crossbeam_channel::{Receiver, Sender};
use horizon::terminal::Session;
use horizon_terminal_core::{
    CoreSenders, StreamCommand, TerminalCommand, TerminalCoreOptions, TerminalSize, TerminalUpdate,
    core_channels, run_terminal_core,
};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// The package's own directory, as cargo gives it to a test it runs: the
/// checkout the test runs from, or the worktree of it.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn package_dir() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
}

/// The built component of the extension `name` (`plugins/<name>`), where
/// `./scripts/extensions.sh build` leaves it. Fails with what to run when
/// it is not there.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn extension(name: &str) -> PathBuf {
    built(
        &format!("target/wasm32-wasip3/debug/horizon_{name}_plugin.wasm"),
        "./scripts/extensions.sh build",
    )
}

/// The scripted agent (`horizon-scripted-agent`), where
/// `cargo build -p horizon-scripted-agent` leaves it. Fails with what to
/// run when it is not there.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn scripted_agent() -> PathBuf {
    built(
        "target/debug/horizon-scripted-agent",
        "cargo build -p horizon-scripted-agent",
    )
}

/// The real agent's program (`rad-agent`), where `./scripts/agent.sh build`
/// leaves it. Fails with what to run when it is not there.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn rad_agent() -> PathBuf {
    built("target/debug/rad-agent", "./scripts/agent.sh build")
}

fn built(relative: &str, command: &str) -> PathBuf {
    let path = package_dir().join(relative);
    assert!(path.is_file(), "no {}: run {command} first", path.display());
    path
}

/// A directory of a test's own: a name of its own each time, removed when
/// it drops.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().expect("a scratch directory")
}

/// A configuration whose person has permitted `extension` to start
/// `program`'s own agent.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn permitting(
    extension: &str,
    program: &horizon::agent_program::AgentProgram,
) -> horizon_config::RawConfig {
    let mut config = horizon_config::RawConfig::default();
    let grant = horizon_config::RawExtensionGrant {
        start: vec![program.own.program.to_string_lossy().into_owned()],
        ..Default::default()
    };
    config.grants.extension.insert(extension.to_string(), grant);
    config
}

/// Names the agent `name` in the agent extension's settings of `config`
/// (`[extension.agent.agents.<name>]`), its entry `entry` as TOML writes
/// it.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn name_agent(config: &mut horizon_config::RawConfig, name: &str, entry: &str) {
    let entry: toml::Table = toml::from_str(entry).expect("an entry");
    let own = config.extension.entry("agent".to_string()).or_default();
    let agents = (own.entry("agents")).or_insert_with(|| toml::Value::Table(Default::default()));
    (agents.as_table_mut().expect("a table")).insert(name.to_string(), toml::Value::Table(entry));
}

/// A project directory `scratch`'s own, a git repository, with a data home
/// of the test's own beside it (`scratch.path().join("data")`): the shell
/// lends the extension what is in it, and tells it where that is.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub fn git_project(scratch: &tempfile::TempDir) -> PathBuf {
    let project = scratch.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    // (Git's own variables, set where the tests run from a hook of git's,
    // would name another repository than the one made here.)
    // SAFETY: nextest runs each test in a process of its own.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            unsafe { std::env::remove_var(name) };
        }
    }
    unsafe { std::env::set_var("HORIZON_DATA_HOME", scratch.path().join("data")) };
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status()
        .unwrap();
    assert!(made.success());
    project
}

/// The shell's view on a page `width` by `height`, over `opening`, each of
/// its terminals a shell on a PTY of its own ([`shell`]): the page, the
/// shell, and the element the view returned.
#[allow(dead_code, reason = "a test file of one view opens no shell")]
pub fn open_shell(
    width: u32,
    height: u32,
    opening: horizon::workspace::Opening,
) -> (
    horizon_ui::App,
    horizon::workspace::Shell,
    horizon_ui::blitz_dom::NodeId,
) {
    let (mut built, mut top) = (None, None);
    let app = horizon_ui::App::new(width, height, "Test", horizon::workspace::css(), || {
        let spawn: horizon::workspace::Spawn = Box::new(|_| shell("sh", TerminalSize::new(80, 24)));
        let (root, shell) = horizon::workspace::view(spawn, opening);
        (built, top) = (Some(shell), Some(root.0));
        root
    });
    app.resolve();
    (app, built.unwrap(), top.unwrap())
}

/// A test that drives the whole shell: what it reads of the shell, and
/// asks of it, as the command line and a person do.
#[allow(dead_code, reason = "each test file uses what it needs of it")]
pub trait OnTheShell: horizon_ui::testing::Driven {
    fn shell(&self) -> &horizon::workspace::Shell;

    /// What the workspace's model says.
    fn model<R>(&self, read: impl FnOnce(&horizon_workspace::Workspace) -> R) -> R {
        self.shell().model.with_untracked(read)
    }

    /// Asks the shell as the command line does for what is answered once
    /// work off the UI thread, or an extension, has answered, and waits
    /// for the answer.
    fn answered(
        &self,
        command: &str,
        args: serde_json::Value,
    ) -> horizon_control::contract::EnvelopeBody {
        use horizon_control::contract::Invoke;
        use horizon_control::host::executor::ControlRequest;
        let (answer, answers) = std::sync::mpsc::channel();
        let request = ControlRequest::Invoke(Invoke {
            command: command.to_string(),
            args,
        });
        (self.shell()).control_answering(&request, move |body| _ = answer.send(body));
        let body = std::cell::RefCell::new(None);
        self.until(command, || {
            let mut body = body.borrow_mut();
            if body.is_none() {
                *body = answers.try_recv().ok();
            }
            body.is_some()
        });
        body.into_inner().expect("an answer")
    }

    /// The chord that turns workspace mode on and off.
    fn chord(&self) {
        self.key_with(
            keyboard_types::Key::Character("'".into()),
            keyboard_types::Modifiers::CONTROL,
        );
    }
}

/// Runs `program` on a PTY of `size`, for as long as the test's process
/// lives.
pub fn shell(program: &str, size: TerminalSize) -> Session {
    let size = size.normalized();
    let pair = (native_pty_system())
        .openpty(PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: size.pixel_width,
            pixel_height: size.pixel_height,
        })
        .expect("a PTY");
    let mut command = CommandBuilder::new(program);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    let child = pair.slave.spawn_command(command).expect("the shell");
    let killer = child.clone_killer();
    drop(child);
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().expect("the PTY's reader");
    let mut writer = pair.master.take_writer().expect("the PTY's writer");
    let master = pair.master;

    let (commands, command_rx) = crossbeam_channel::unbounded();
    let (update_tx, updates) = crossbeam_channel::unbounded();
    let (pty_tx, pty_rx) = crossbeam_channel::unbounded();
    let (senders, receivers) = core_channels();

    let read_updates = update_tx.clone();
    thread::spawn(move || read_pty(&mut *reader, pty_tx, read_updates));
    // What the loop writes to the PTY: its answers, and the view's bytes.
    let (written_tx, written_rx) = crossbeam_channel::unbounded();
    thread::spawn(move || {
        run_terminal_core(
            size,
            TerminalCoreOptions::default(),
            pty_rx,
            receivers,
            written_tx,
            update_tx,
        );
    });
    thread::spawn(move || {
        run_writer(
            master,
            &mut *writer,
            killer,
            command_rx,
            written_rx,
            senders,
        );
    });
    Session::from_channels(commands, updates)
}

fn read_pty(reader: &mut dyn Read, pty_tx: Sender<Vec<u8>>, update_tx: Sender<TerminalUpdate>) {
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(read) if read > 0 && pty_tx.send(buffer[..read].to_vec()).is_ok() => {}
            _ => {
                let _ = update_tx.send(TerminalUpdate::Exited);
                return;
            }
        }
    }
}

fn run_writer(
    master: Box<dyn MasterPty + Send>,
    writer: &mut dyn Write,
    mut killer: Box<dyn ChildKiller + Send + Sync>,
    command_rx: Receiver<TerminalCommand>,
    written: Receiver<Vec<u8>>,
    senders: CoreSenders,
) {
    let CoreSenders {
        resize_tx,
        input_tx,
        color_scheme_tx,
        stream_tx,
        hand_over_tx: _,
    } = senders;
    // (Once the loop is gone, nothing more is written; a command is still
    // heard, a shutdown above all.)
    let mut written = written;
    loop {
        crossbeam_channel::select! {
            recv(written) -> bytes => match bytes {
                Ok(bytes) => {
                    let _ = writer.write_all(&bytes);
                    let _ = writer.flush();
                }
                Err(_) => written = crossbeam_channel::never(),
            },
            recv(command_rx) -> command => {
                let Ok(command) = command else {
                    return;
                };
                match command {
                    // Through the loop, which writes it after what the PTY
                    // has asked is answered.
                    TerminalCommand::Input(bytes) => {
                        let _ = input_tx.send(bytes);
                    }
                    TerminalCommand::Resize(size) => {
                        let size = size.normalized();
                        let _ = master.resize(PtySize {
                            rows: size.rows,
                            cols: size.cols,
                            pixel_width: size.pixel_width,
                            pixel_height: size.pixel_height,
                        });
                        let _ = resize_tx.send(size);
                    }
                    TerminalCommand::SetColorScheme(scheme) => {
                        let _ = color_scheme_tx.send(scheme);
                    }
                    TerminalCommand::WantState => {
                        let _ = stream_tx.send(StreamCommand::Want);
                    }
                    TerminalCommand::StopState => {
                        let _ = stream_tx.send(StreamCommand::Stop);
                    }
                    TerminalCommand::OutputTaken(bytes) => {
                        let _ = stream_tx.send(StreamCommand::Taken(bytes));
                    }
                    TerminalCommand::Shutdown => {
                        let _ = killer.kill();
                        return;
                    }
                }
            }
        }
    }
}
