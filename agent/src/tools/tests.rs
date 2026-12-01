use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;

fn place() -> (tempfile::TempDir, Arc<Place>) {
    let dir = tempfile::tempdir().unwrap();
    let place = Arc::new(Place::for_test(dir.path()));
    (dir, place)
}

async fn call(place: &Arc<Place>, name: &str, arguments: Value) -> output::Response {
    let input = Input::parse(name, arguments).unwrap();
    run(place, &input, &CancellationToken::new()).await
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
    let outside = reach(&place, "fs_read", json!({"path": "/etc/hostname"})).unwrap();
    assert_eq!(outside.reads_outside.as_deref(), Some("/etc/hostname"));
    let inside = reach(&place, "fs_read", json!({"path": "a.txt"})).unwrap();
    assert_eq!(inside, Reach::default());
    let git = reach(
        &place,
        "fs_write",
        json!({"path": ".git/config", "content": ""}),
    )
    .unwrap();
    assert_eq!(git.writes_git_metadata.as_deref(), Some(".git/config"));
    // No sandbox here: a `bash` call runs on the host.
    let bash = reach(&place, "bash", json!({"command": "true"})).unwrap();
    assert!(bash.runs_on_host);
    assert_eq!(reach(&place, "fs_read", json!({"no": "path"})), None);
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
    let slow = call(
        &place,
        "bash",
        json!({"command": "sleep 5", "timeout_secs": 1}),
    )
    .await
    .to_json();
    assert_eq!(slow["termination"], json!("timed_out"), "{slow}");
}

#[tokio::test]
async fn a_cancelled_bash_call_ends_its_process_group() {
    let (dir, place) = place();
    let marker = dir.path().join("still-running");
    let input = Input::parse(
        "bash",
        json!({"command": format!("(sleep 2; touch {}) & wait", marker.display())}),
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        stop.cancel();
    });
    let ended = run(&place, &input, &cancel).await.to_json();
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
    let fresh = Arc::new(Place::for_test(dir.path()));
    fs::restore_versions(&fresh, [("fs_read", &read)]);
    let edited = call(
        &fresh,
        "fs_edit",
        json!({"path": "a.txt", "edits": [{"old_string": "x", "new_string": "y"}]}),
    )
    .await
    .to_json();
    assert_eq!(edited["applied_count"], json!(1), "{edited}");
}
