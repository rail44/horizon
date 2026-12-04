use std::fs;

use super::*;

/// A repository at `dir/repo` whose levels `app`, `lib` and `lib/deep`
/// each have a file, as does its top.
fn layout(dir: &Path) -> PathBuf {
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    for (level, says) in [
        ("", "the top's"),
        ("app", "the app's"),
        ("lib", "the lib's"),
        ("lib/deep", "the deep one's"),
    ] {
        fs::create_dir_all(repo.join(level)).unwrap();
        fs::write(repo.join(level).join("AGENTS.md"), format!("{says}\n")).unwrap();
    }
    fs::create_dir_all(repo.join("lib/plain")).unwrap();
    repo.canonicalize().unwrap()
}

fn labels(files: &[File]) -> Vec<&str> {
    files.iter().map(|file| file.label.as_str()).collect()
}

#[test]
fn a_file_reached_gives_the_levels_up_to_the_top_the_prompt_does_not_hold() {
    let dir = tempfile::tempdir().unwrap();
    let repo = layout(dir.path());
    let prompting = Prompting::new(None, vec![repo.clone()]);
    // Working at the top, a file two levels down gives both levels, those
    // above first.
    let reached = [repo.join("lib/deep/a.rs")];
    assert_eq!(
        labels(&files(&prompting, &repo, &reached)),
        ["lib/AGENTS.md", "lib/deep/AGENTS.md"]
    );
    // Working in `app`, a file beside it gives its own levels, not the top
    // the prompt holds; nor a level without a file.
    let reached = [repo.join("lib/plain/b.rs"), repo.join("app/c.rs")];
    assert_eq!(
        labels(&files(&prompting, &repo.join("app"), &reached)),
        ["lib/AGENTS.md"]
    );
}

#[test]
fn a_project_not_trusted_gives_nothing_as_it_is_reached() {
    let dir = tempfile::tempdir().unwrap();
    let repo = layout(dir.path());
    let prompting = Prompting::new(None, Vec::new());
    assert!(files(&prompting, &repo, &[repo.join("lib/deep/a.rs")]).is_empty());
}

#[test]
fn a_file_is_given_again_when_the_model_no_longer_sees_it_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let repo = layout(dir.path());
    let prompting = Prompting::new(None, vec![repo.clone()]);
    let reached = [repo.join("lib/deep/a.rs")];
    let found = || files(&prompting, &repo, &reached);

    let given = message(&found(), 10_000);
    let text = given.as_concat_text();
    assert!(text.starts_with("<instructions>\nHorizon wrote this, not the person"));
    assert!(text.ends_with("</instructions>"), "{text}");
    assert!(
        text.find("## lib/AGENTS.md\n\nthe lib's").unwrap()
            < text
                .find("## lib/deep/AGENTS.md\n\nthe deep one's")
                .unwrap(),
        "{text}"
    );
    assert!(!given.is_user_visible() && given.is_agent_visible());
    assert!(given.metadata.operation_note(NAME, NOTE).is_some());

    let mut conversation = Conversation::new_unvalidated(vec![given.clone()]);
    assert!(unseen(&conversation, found()).is_empty());

    // A file that changed is given again, alone.
    fs::write(repo.join("lib/AGENTS.md"), "the lib's, now\n").unwrap();
    assert_eq!(labels(&unseen(&conversation, found())), ["lib/AGENTS.md"]);
    conversation = Conversation::new_unvalidated(vec![
        given.clone(),
        message(&unseen(&conversation, found()), 10_000),
    ]);
    assert!(unseen(&conversation, found()).is_empty());

    // Compacted away, both are given again.
    let hidden: Vec<Message> = (conversation.messages().iter())
        .map(|message| message.clone().with_visibility(false, false))
        .collect();
    let conversation = Conversation::new_unvalidated(hidden);
    assert_eq!(
        labels(&unseen(&conversation, found())),
        ["lib/AGENTS.md", "lib/deep/AGENTS.md"]
    );
}

#[test]
fn a_fingerprint_is_the_same_in_every_process() {
    assert_eq!(fingerprint(""), "cbf29ce484222325");
    assert_eq!(fingerprint("a"), "af63dc4c8601ec8c");
}
