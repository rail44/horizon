use std::fs;

use oi_kit_agent::operation::Operation;
use oi_kit_provider_types::conversation::Conversation;

use super::*;

/// A repository at `dir/repo` with a level `app` below its top, and a home.
fn layout(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let repo = dir.join("repo");
    let app = repo.join("app");
    let home = dir.join("home");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(home.join(".agents")).unwrap();
    (repo, app, home)
}

#[test]
fn the_users_file_comes_first_then_the_projects_from_its_top_down() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, app, home) = layout(dir.path());
    fs::write(dir.path().join("AGENTS.md"), "above the repo\n").unwrap();
    fs::write(home.join(".agents/AGENTS.md"), "the user's\n").unwrap();
    fs::write(repo.join("AGENTS.md"), "the top's\n").unwrap();
    fs::write(repo.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
    fs::write(app.join("AGENTS.md"), "the app's\n").unwrap();
    fs::write(app.join("CLAUDE.md"), "another client's\n").unwrap();
    let prompting = Prompting::new(Some(home), vec![repo]);
    let text = section(&prompting, &app, Some(100_000)).unwrap();
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle}: {text}"))
    };
    assert!(at("## ~/.agents/AGENTS.md\n\nthe user's") < at("## AGENTS.md\n\nthe top's"));
    assert!(at("the top's") < at("## app/AGENTS.md\n\nthe app's"));
    // Another client's own file is not read, nor anything above the
    // repository.
    assert!(
        !text.contains("@AGENTS.md")
            && !text.contains("another client's")
            && !text.contains("above the repo"),
        "{text}"
    );
}

#[test]
fn a_project_not_trusted_gives_its_files_to_no_one() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, app, home) = layout(dir.path());
    fs::write(repo.join("AGENTS.md"), "the top's\n").unwrap();
    assert_eq!(
        section(&Prompting::new(Some(home.clone()), Vec::new()), &app, None),
        None
    );
    fs::write(home.join(".agents/AGENTS.md"), "the user's\n").unwrap();
    let text = section(&Prompting::new(Some(home), Vec::new()), &app, None).unwrap();
    assert!(
        text.contains("the user's") && !text.contains("the top's"),
        "{text}"
    );
}

#[test]
fn a_worktree_of_a_trusted_project_is_trusted_and_reads_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let worktree = dir.path().join("tree");
    fs::create_dir_all(repo.join(".git/worktrees/tree")).unwrap();
    fs::write(repo.join(".git/worktrees/tree/commondir"), "../..\n").unwrap();
    fs::create_dir_all(&worktree).unwrap();
    let gitdir = repo.join(".git/worktrees/tree");
    fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", gitdir.display()),
    )
    .unwrap();
    fs::write(repo.join("AGENTS.md"), "the rules\n").unwrap();
    fs::write(worktree.join("AGENTS.md"), "the rules\n").unwrap();
    let prompting = Prompting::new(None, vec![repo.clone()]);
    assert_eq!(
        section(&prompting, &worktree, None),
        section(&prompting, &repo, None)
    );
    assert!(
        section(&prompting, &worktree, None)
            .unwrap()
            .contains("the rules")
    );
}

#[test]
fn instructions_over_the_budget_are_cut_and_say_where_the_rest_is() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, app, _) = layout(dir.path());
    fs::write(repo.join("AGENTS.md"), "x".repeat(3_000)).unwrap();
    fs::write(app.join("AGENTS.md"), "the app's\n").unwrap();
    let prompting = Prompting::new(None, vec![repo.clone()]);
    // 5% of 10,000 tokens: 2,000 characters.
    let text = section(&prompting, &app, Some(10_000)).unwrap();
    assert!(!text.contains("the app's"), "{text}");
    assert!(text.contains("cut here, at 2000 characters"), "{text}");
    let top = repo.join("AGENTS.md").display().to_string();
    let below = app.join("AGENTS.md").display().to_string();
    assert!(
        text.contains(&format!("fs_read: {top}, {below}.")),
        "{text}"
    );
    let roomy = section(&prompting, &app, Some(1_000_000)).unwrap();
    assert!(
        roomy.contains("the app's") && !roomy.contains("cut here"),
        "{roomy}"
    );
}

struct Observed(Option<&'static str>);

impl ObservedModel for Observed {
    fn observed_model(&self) -> Option<&str> {
        self.0
    }
}

async fn read(repository: &Repository, observed: Option<&'static str>) -> String {
    let parts = Operation::<Observed, ()>::prompt_parts(
        repository,
        &Observed(observed),
        &Conversation::empty(),
    )
    .await
    .unwrap();
    parts
        .into_iter()
        .find_map(|(name, text)| (name == SECTION).then_some(text))
        .unwrap()
}

#[tokio::test]
async fn the_section_is_read_again_only_when_the_window_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, app, home) = layout(dir.path());
    let file = repo.join("AGENTS.md");
    fs::write(&file, "one\n").unwrap();
    let prompting = Arc::new(Prompting::new(Some(home), vec![repo]));
    let window = Arc::new(Window::new("auto", None, None, None, "openai".into()));
    let repository = Repository::read(prompting, &app, window);
    let first = read(&repository, None).await;
    assert!(first.contains("one"), "{first}");
    fs::write(&file, "two\n").unwrap();
    let second = read(&repository, None).await;
    assert!(
        second.contains("one") && !second.contains("two"),
        "{second}"
    );
    let third = read(&repository, Some("gpt-4o")).await;
    assert!(third.contains("two") && !third.contains("one"), "{third}");
}
