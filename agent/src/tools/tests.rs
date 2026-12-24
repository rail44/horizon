#[path = "../../tests/fixtures/mod.rs"]
mod fixtures;

use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;
use fixtures::git;

fn place() -> (tempfile::TempDir, Working) {
    let dir = tempfile::tempdir().unwrap();
    let place = Working::of(Place::for_test(dir.path()));
    (dir, place)
}

async fn call(place: &Working, name: &str, arguments: Value) -> output::Response {
    run(place, None, name, arguments, &CancellationToken::new()).await
}

#[tokio::test]
async fn a_read_is_a_numbered_window_that_says_where_to_continue() {
    let (dir, place) = place();
    std::fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let read = call(&place, "fs_read", json!({"path": "a.txt", "limit": 2}))
        .await
        .to_json();
    assert_eq!(read["content"], json!("     1\tone\n     2\ttwo\n"));
    assert_eq!(read["total_lines"], json!(3));
    assert_eq!(read["next_offset"], json!(3));
    let rest = call(&place, "fs_read", json!({"path": "a.txt", "offset": 3}))
        .await
        .to_json();
    assert_eq!(rest["content"], json!("     3\tthree\n"));
    assert_eq!(rest["next_offset"], Value::Null);
}

#[tokio::test]
async fn a_file_is_overwritten_only_once_read_and_unchanged() {
    let (dir, place) = place();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "old\n").unwrap();
    let refused = call(
        &place,
        "fs_write",
        json!({"path": "a.txt", "content": "new\n"}),
    )
    .await;
    assert!(
        refused.to_json()["message"]
            .as_str()
            .unwrap()
            .contains("read it first")
    );

    call(&place, "fs_read", json!({"path": "a.txt"})).await;
    let written = call(
        &place,
        "fs_write",
        json!({"path": "a.txt", "content": "new\n"}),
    )
    .await;
    assert_eq!(written.to_json()["created"], json!(false));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");

    let created = call(
        &place,
        "fs_write",
        json!({"path": "d/b.txt", "content": "b"}),
    )
    .await;
    assert_eq!(created.to_json()["created"], json!(true));
    // Changed on disk since: read again.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&path, "elsewhere\n").unwrap();
    let stale = call(&place, "fs_write", json!({"path": "a.txt", "content": "x"})).await;
    assert!(
        stale.to_json()["message"]
            .as_str()
            .unwrap()
            .contains("changed on disk")
    );
}

#[tokio::test]
async fn edits_are_placed_against_the_file_as_it_was_and_applied_together_or_not_at_all() {
    let (dir, place) = place();
    let path = dir.path().join("a.rs");
    std::fs::write(&path, "fn a() {}\nfn b() {}\n").unwrap();
    call(&place, "fs_read", json!({"path": "a.rs"})).await;

    let edited = call(
        &place,
        "fs_edit",
        json!({"path": "a.rs", "edits": [
            {"old_string": "fn a() {}", "new_string": "fn a() { 1 }"},
            {"old_string": "fn b() {}", "new_string": "fn b() { 2 }"},
        ]}),
    )
    .await;
    assert_eq!(
        edited.to_json()["applied_count"],
        json!(2),
        "{}",
        edited.to_json()
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "fn a() { 1 }\nfn b() { 2 }\n"
    );

    // One edit that does not place: nothing is written.
    let refused = call(
        &place,
        "fs_edit",
        json!({"path": "a.rs", "edits": [
            {"old_string": "fn a() { 1 }", "new_string": "fn a() {}"},
            {"old_string": "no such text", "new_string": "x"},
        ]}),
    )
    .await
    .to_json();
    assert_eq!(refused["failed_index"], json!(1), "{refused}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "fn a() { 1 }\nfn b() { 2 }\n"
    );
}

#[tokio::test]
async fn text_that_differs_in_quotes_and_trailing_spaces_is_still_found() {
    let (dir, place) = place();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "say \u{201c}hi\u{201d}   \nnext\n").unwrap();
    call(&place, "fs_read", json!({"path": "a.txt"})).await;
    let edited = call(
        &place,
        "fs_edit",
        json!({"edits": [{"path": "a.txt", "old_string": "say \"hi\"", "new_string": "say \"bye\""}]}),
    )
    .await
    .to_json();
    assert_eq!(edited["edits"][0]["normalized"], json!(true), "{edited}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "say \"bye\"\nnext\n"
    );
}

#[tokio::test]
async fn files_are_found_by_glob_and_lines_by_pattern() {
    let (dir, place) = place();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "// TODO one\nfn a() {}\n").unwrap();
    std::fs::write(dir.path().join("b.md"), "TODO two\n").unwrap();
    let root = dir.path().display().to_string();
    let found = call(
        &place,
        "fs_glob",
        json!({"base_path": root, "pattern": "**/*.rs"}),
    )
    .await;
    assert_eq!(found.to_json()["returned_count"], json!(1));
    let lines = call(
        &place,
        "fs_grep",
        json!({"path": ".", "pattern": "TODO", "glob": "*.rs"}),
    )
    .await
    .to_json();
    assert_eq!(lines["returned_count"], json!(1), "{lines}");
    assert_eq!(lines["matches"][0]["line"], json!("// TODO one"));
    assert_eq!(lines["matches"][0]["line_number"], json!(1));
}

#[test]
fn what_a_call_reaches_is_told_from_its_arguments() {
    let (dir, place) = place();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    let outside = reach(&place, None, "fs_read", json!({"path": "/etc/hostname"})).unwrap();
    assert_eq!(outside.reads_outside.as_deref(), Some("/etc/hostname"));
    let inside = reach(&place, None, "fs_read", json!({"path": "a.txt"})).unwrap();
    assert_eq!(inside, Reach::default());
    let git = reach(
        &place,
        None,
        "fs_write",
        json!({"path": ".git/config", "content": ""}),
    )
    .unwrap();
    assert_eq!(git.writes_git_metadata.as_deref(), Some(".git/config"));
    // No sandbox here: a `bash` call runs on the host.
    let bash = reach(&place, None, "bash", json!({"command": "true"})).unwrap();
    assert!(bash.runs_on_host);
    assert_eq!(reach(&place, None, "fs_read", json!({"no": "path"})), None);
}

#[tokio::test]
async fn bash_runs_in_the_workspace_and_tells_how_it_ended() {
    let (dir, place) = place();
    let ran = call(
        &place,
        "bash",
        json!({"command": "pwd; echo err >&2; exit 3"}),
    )
    .await
    .to_json();
    assert_eq!(ran["termination"], json!("exited"));
    assert_eq!(ran["exit_code"], json!(3));
    let output = ran["output"].as_str().unwrap();
    assert!(
        output.contains(&*dir.path().canonicalize().unwrap().to_string_lossy()),
        "{output}"
    );
    assert!(output.contains("err"), "{output}");
    // A command still running at its timeout goes on in the background.
    let slow = call(
        &place,
        "bash",
        json!({"command": "sleep 5", "timeout_secs": 1}),
    )
    .await
    .to_json();
    assert_eq!(slow["termination"], json!("background"), "{slow}");
    assert!(place.jobs().stop(slow["job_id"].as_str().unwrap()).await);
}

#[tokio::test]
async fn a_bash_calls_messages_are_in_english_whatever_the_hosts_locale() {
    let (_dir, place) = place();
    let ran = call(&place, "bash", json!({"command": "echo $LC_MESSAGES"}))
        .await
        .to_json();
    assert_eq!(ran["output"].as_str().unwrap().trim(), "C", "{ran}");
    let missing = call(
        &place,
        "bash",
        json!({"command": "ls /no-such-path-of-horizons"}),
    )
    .await
    .to_json();
    assert!(
        missing["output"]
            .as_str()
            .unwrap()
            .contains("No such file or directory"),
        "{missing}"
    );
}

#[tokio::test]
async fn a_cancelled_bash_call_ends_its_process_group() {
    let (dir, place) = place();
    let marker = dir.path().join("still-running");
    let arguments = json!({"command": format!("(sleep 2; touch {}) & wait", marker.display())});
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        stop.cancel();
    });
    let ended = run(&place, None, "bash", arguments, &cancel)
        .await
        .to_json();
    assert_eq!(ended["termination"], json!("terminated"), "{ended}");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!marker.exists(), "a child of the cancelled command went on");
}

#[tokio::test]
async fn versions_restored_from_what_calls_answered_let_an_edit_go_without_a_read() {
    let (dir, place) = place();
    std::fs::write(dir.path().join("a.txt"), "x\n").unwrap();
    let read = call(&place, "fs_read", json!({"path": "a.txt"}))
        .await
        .to_json();
    let fresh = Working::of(Place::for_test(dir.path()));
    fs::restore_versions(&fresh, [(ToolName::FsRead, &read)]);
    let edited = call(
        &fresh,
        "fs_edit",
        json!({"path": "a.txt", "edits": [{"old_string": "x", "new_string": "y"}]}),
    )
    .await
    .to_json();
    assert_eq!(edited["applied_count"], json!(1), "{edited}");
}

#[test]
fn a_session_reaches_its_granted_hosts_and_those_a_person_let_it() {
    let dir = tempfile::tempdir().unwrap();
    let grants = place::Grants {
        trees: Vec::new(),
        domains: vec!["crates.io".into(), "*.github.com".into()],
    };
    let place = Working::of(Place::new(
        dir.path(),
        grants,
        Arc::new(place::NoSandbox),
        dir.path().join(".tmp"),
    ));
    assert!(place.reaches("crates.io"));
    assert!(place.reaches("api.github.com"));
    assert!(!place.reaches("github.com"));
    assert!(!place.reaches("docs.rs"));
    // A fetch of a host not reached yet says so; a search reaches nowhere.
    let fetch = reach(
        &place,
        None,
        "web_fetch",
        json!({ "url": "https://docs.rs/x" }),
    )
    .unwrap();
    assert_eq!(fetch.hosts, ["docs.rs"]);
    assert!(
        reach(&place, None, "web_search", json!({ "query": "x" }))
            .unwrap()
            .hosts
            .is_empty()
    );
    // A private address is not a URL web_fetch takes.
    assert!(
        reach(
            &place,
            None,
            "web_fetch",
            json!({ "url": "http://127.0.0.1/" })
        )
        .is_none()
    );
    place.allowed().allow_host("Docs.rs");
    assert!(place.reaches("docs.rs"));
    let fetch = reach(
        &place,
        None,
        "web_fetch",
        json!({ "url": "https://docs.rs/x" }),
    )
    .unwrap();
    assert!(fetch.hosts.is_empty());
    // bash's sandbox reaches it too.
    assert!(
        bash::containment(&place, &bash_input("true"))
            .domains
            .contains(&"docs.rs".to_string())
    );
}

/// `bash`'s input for `command`.
fn bash_input(command: &str) -> input::Bash {
    serde_json::from_value(json!({ "command": command })).unwrap()
}

/// A repository with one commit in `dir`.
fn repository(dir: &std::path::Path) -> std::path::PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["-c", "init.defaultBranch=main", "init", "-q"]);
    std::fs::create_dir_all(repo.join(".git/hooks")).unwrap();
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    let author = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
    ];
    git(&repo, &[&author[..], &["commit", "-q", "-m", "a"]].concat());
    repo.canonicalize().unwrap()
}

#[test]
fn a_projects_grants_follow_its_repository_wherever_a_session_starts() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let tree = dir.path().join("granted-tree");
    std::fs::create_dir_all(&tree).unwrap();
    let tree = tree.canonicalize().unwrap();
    let grant = |root: PathBuf| crate::config::ProjectGrant {
        root,
        trees: vec![tree.clone()],
        domains: vec!["build-cache.internal".to_string()],
    };
    let places = place::Places::new(
        vec![grant(repo.clone())],
        Arc::new(place::NoSandbox),
        dir.path().join("tmp"),
    );
    let grants = |start: &std::path::Path| {
        let place = places.place("s", start, start);
        (place.grants().trees.clone(), place.grants().domains.clone())
    };
    let expected = (vec![tree.clone()], vec!["build-cache.internal".to_string()]);
    // At the top level.
    assert_eq!(grants(&repo), expected);
    // In a subdirectory.
    let sub = repo.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    assert_eq!(grants(&sub), expected);
    // In a linked worktree inside the main checkout's directory.
    let inside = worktree::enter(&repo).unwrap();
    assert_eq!(grants(&inside.worktree), expected);
    // In a linked worktree outside the main checkout's directory.
    let outside = dir.path().join("outside-worktree");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "outside",
            outside.to_str().unwrap(),
        ],
    );
    assert_eq!(grants(&outside), expected);
    // Outside a repository, by its own directory.
    let plain = dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let plain_places = place::Places::new(
        vec![grant(plain.canonicalize().unwrap())],
        Arc::new(place::NoSandbox),
        dir.path().join("tmp-plain"),
    );
    let place = plain_places.place("s", &plain, &plain);
    assert_eq!(place.grants().trees, vec![tree.clone()]);
    // A parent directory of the repository grants nothing to it.
    let parent_places = place::Places::new(
        vec![grant(dir.path().canonicalize().unwrap())],
        Arc::new(place::NoSandbox),
        dir.path().join("tmp-parent"),
    );
    assert!(
        parent_places
            .place("s", &repo, &repo)
            .grants()
            .trees
            .is_empty()
    );
    // A different repository cloned inside the project's directory gets none.
    let nested = repo.join("nested");
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            repo.to_str().unwrap(),
            nested.to_str().unwrap(),
        ],
    );
    let place = places.place("s", &nested, &nested);
    assert!(place.grants().trees.is_empty(), "{:?}", place.grants());
    assert!(place.grants().domains.is_empty());
}

#[test]
fn a_primary_checkout_is_written_only_once_a_person_allowed_it() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let place = Working::of(Place::for_test(&repo));
    assert!(place.primary_read_only());

    // The sandbox does not write the checkout, its metadata included.
    let contained = bash::containment(&place, &bash_input("touch b.txt"));
    assert!(
        !contained.writable.iter().any(|tree| repo.starts_with(tree)),
        "{contained:?}"
    );
    // The file tools say they write it.
    let write = reach(
        &place,
        None,
        "fs_write",
        json!({ "path": "b.txt", "content": "b" }),
    )
    .unwrap();
    assert_eq!(write.writes_primary_checkout.as_deref(), Some("b.txt"));
    assert!(
        reach(&place, None, "fs_read", json!({ "path": "a.txt" }))
            .unwrap()
            .writes_primary_checkout
            .is_none()
    );

    place.allowed().allow_primary();
    assert!(!place.primary_read_only());
    let contained = bash::containment(&place, &bash_input("touch b.txt"));
    assert!(contained.writable.contains(&repo), "{contained:?}");
    assert!(
        contained.read_only.contains(&repo.join(".git/hooks")),
        "{contained:?}"
    );
    let write = reach(
        &place,
        None,
        "fs_write",
        json!({ "path": "b.txt", "content": "b" }),
    )
    .unwrap();
    assert!(write.writes_primary_checkout.is_none());
}

#[test]
fn a_write_to_the_sessions_temporary_directory_is_not_a_write_of_the_primary_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let temp = dir.path().join("tmp");
    let place = Working::of(Place::new(
        &repo,
        place::Grants::default(),
        Arc::new(place::NoSandbox),
        temp,
    ));
    assert!(place.primary_read_only());

    let scratch = place.temp_dir().unwrap().join("spike/probe/Cargo.toml");
    let scratch_arg = scratch.to_string_lossy().into_owned();
    let write = reach(
        &place,
        None,
        "fs_write",
        json!({ "path": scratch_arg, "content": "" }),
    )
    .unwrap();
    assert!(write.writes_primary_checkout.is_none(), "{write:?}");
    let edit = reach(
        &place,
        None,
        "fs_edit",
        json!({ "path": scratch_arg, "edits": [
            { "old_string": "a", "new_string": "b" },
        ] }),
    )
    .unwrap();
    assert!(edit.writes_primary_checkout.is_none(), "{edit:?}");

    // A write in the checkout itself still asks.
    let write = reach(
        &place,
        None,
        "fs_write",
        json!({ "path": "b.txt", "content": "b" }),
    )
    .unwrap();
    assert_eq!(write.writes_primary_checkout.as_deref(), Some("b.txt"));
}

#[test]
fn a_worktrees_sandbox_writes_the_repositorys_common_git_directory_but_not_its_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository(dir.path());
    let entered = worktree::enter(&repo).unwrap();
    let place = Working::of(Place::for_test(&entered.root));
    assert!(!place.primary_read_only());
    let contained = bash::containment(&place, &bash_input("git commit"));
    assert!(contained.writable.contains(&entered.root), "{contained:?}");
    assert!(
        contained.writable.contains(&repo.join(".git")),
        "{contained:?}"
    );
    assert!(
        contained.read_only.contains(&repo.join(".git/hooks")),
        "{contained:?}"
    );
    assert!(
        contained.read_only.contains(&entered.root.join(".git")),
        "{contained:?}"
    );
}

#[test]
fn in_the_read_only_mode_the_sandbox_writes_only_the_temporary_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let tree = tempfile::tempdir().unwrap();
    let place = Working::of(Place::new(
        &root,
        place::Grants {
            trees: vec![tree.path().to_path_buf()],
            domains: Vec::new(),
        },
        Arc::new(place::NoSandbox),
        root.join(".tmp"),
    ));
    let contained = bash::containment(&place, &bash_input("true"));
    assert!(contained.writable.contains(&root), "{contained:?}");
    assert_eq!(contained.writable.len(), 2, "{contained:?}");

    place.data.insert(crate::approval::Mode::ReadOnly);
    let contained = bash::containment(&place, &bash_input("true"));
    assert!(contained.writable.is_empty(), "{contained:?}");
    assert_eq!(contained.temp_dir, Some(root.join(".tmp")));
    place.data.insert(crate::approval::Mode::Ask);
    assert!(
        !bash::containment(&place, &bash_input("true"))
            .writable
            .is_empty()
    );
}

#[tokio::test]
async fn a_foreground_call_returns_when_its_shell_exits_and_ends_what_it_left_running() {
    let (dir, place) = place();
    let marker = dir.path().join("left-running");
    let started = std::time::Instant::now();
    let ran = tokio::time::timeout(
        Duration::from_secs(10),
        call(
            &place,
            "bash",
            json!({"command": format!("echo started; (sleep 2; touch {}) &", marker.display())}),
        ),
    )
    .await
    .expect("the call waited for what the command left running")
    .to_json();
    assert!(started.elapsed() < Duration::from_secs(2), "{ran}");
    assert_eq!(ran["termination"], json!("exited"), "{ran}");
    assert!(ran["output"].as_str().unwrap().contains("started"), "{ran}");
    let said = ran["left_running"].as_str().unwrap_or_default();
    assert!(said.contains("run_in_background"), "{ran}");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!marker.exists(), "what the command left running went on");
}

#[test]
fn a_search_without_a_key_reaches_exas_public_server_once_a_person_lets_it() {
    use web::search::{Exa, ExaPublic};
    let dir = tempfile::tempdir().unwrap();
    let place = Working::of(Place::for_test(dir.path()));
    let search = json!({ "query": "x" });
    let keyless: Arc<dyn web::Search> = Arc::new(ExaPublic::new().unwrap());
    let asked = reach(&place, Some(&keyless), "web_search", search.clone()).unwrap();
    assert_eq!(asked.hosts, ["mcp.exa.ai"]);
    place.allowed().allow_host("mcp.exa.ai");
    assert!(
        (reach(&place, Some(&keyless), "web_search", search.clone()).unwrap())
            .hosts
            .is_empty()
    );
    // A key of the person's names the service: it is not asked about.
    let place = Working::of(Place::for_test(dir.path()));
    let keyed: Arc<dyn web::Search> = Arc::new(Exa::with_key(Some("key".into())).unwrap());
    assert!(
        (reach(&place, Some(&keyed), "web_search", search).unwrap())
            .hosts
            .is_empty()
    );
}

#[test]
fn a_call_is_shown_by_its_group_as_what_it_does_and_to_what() {
    use crate::parts::{Calls, Kind, ShowsCalls};
    let groups: Vec<Arc<dyn ShowsCalls>> = (groups(None).into_iter())
        .map(|group| -> Arc<dyn ShowsCalls> { group })
        .collect();
    let calls = Calls::new(groups);
    let read = calls.shown("fs_read", &json!({"path": "src/a.rs"}));
    assert_eq!(read.title, "Read src/a.rs");
    assert_eq!(read.kind, Kind::Read);
    assert_eq!(read.paths, ["src/a.rs"]);
    let run = calls.shown("bash", &json!({"command": "cargo test\necho done"}));
    assert_eq!(
        (run.title.as_str(), run.kind),
        ("Run cargo test", Kind::Execute)
    );
    assert_eq!(
        calls.shown("fs_grep", &json!({"pattern": "todo"})).title,
        "Search todo"
    );
    // An edit names each file once, in order.
    let edit = calls.shown(
        "fs_edit",
        &json!({"edits": [
            {"path": "a.rs", "old_string": "x", "new_string": "y"},
            {"path": "/abs/b.rs", "old_string": "x", "new_string": "y"},
            {"path": "a.rs", "old_string": "z", "new_string": "w"},
        ]}),
    );
    assert_eq!(edit.title, "Edit a.rs, /abs/b.rs");
    assert_eq!(edit.paths, ["a.rs", "/abs/b.rs"]);
    // A tool no group has is shown by its name.
    let other = calls.shown("task", &json!({}));
    assert_eq!((other.title.as_str(), other.kind), ("task", Kind::Other));
}
