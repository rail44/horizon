use std::fs;

use super::*;

/// Writes a skill `name` saying `description` under `dir`, with `extra`
/// frontmatter.
fn skill(dir: &Path, name: &str, description: &str, extra: &str) {
    let at = dir.join(name);
    fs::create_dir_all(&at).unwrap();
    fs::write(
        at.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n{extra}---\n\nDo {name}.\n"),
    )
    .unwrap();
}

fn names(skills: &[Skill]) -> Vec<(String, String)> {
    let mut names: Vec<_> = (skills.iter())
        .map(|skill| (skill.name.clone(), skill.description.clone()))
        .collect();
    names.sort();
    names
}

#[test]
fn the_nearest_skill_of_a_name_wins_and_those_for_a_person_alone_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let below = repo.join("app");
    let home = dir.path().join("home");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&below).unwrap();
    // Above the repository: not reached.
    skill(
        &dir.path().join(".agents/skills"),
        "outside",
        "above the repo",
        "",
    );
    skill(&repo.join(".agents/skills"), "deploy", "the top's", "");
    skill(&below.join(".agents/skills"), "deploy", "the level's", "");
    // Another client's own directory: not read.
    skill(&below.join(".claude/skills"), "theirs", "claude's", "");
    skill(&below.join(".horizon/skills"), "review", "horizon's", "");
    skill(&below.join(".agents/skills"), "review", "agents'", "");
    skill(
        &below.join(".agents/skills"),
        "release",
        "by hand",
        "disable-model-invocation: true\n",
    );
    skill(&home.join(".agents/skills"), "review", "the user's", "");
    skill(
        &home.join(".agents/skills"),
        "notes",
        "the user's notes",
        "",
    );
    skill(&home.join(".claude/skills"), "theirs", "claude's", "");

    let prompting = Prompting::new(Some(home.clone()), vec![repo.clone()]);
    let found = find(&prompting, &below);
    assert_eq!(
        names(&found),
        [
            ("deploy".into(), "the level's".into()),
            ("notes".into(), "the user's notes".into()),
            ("review".into(), "horizon's".into()),
        ]
    );
    let notes = found.iter().find(|skill| skill.name == "notes").unwrap();
    assert!(notes.global);
    // A project not trusted adds none of its own; the user's still come.
    let untrusted = find(&Prompting::new(Some(home), Vec::new()), &below);
    assert_eq!(
        names(&untrusted),
        [
            ("notes".into(), "the user's notes".into()),
            ("review".into(), "the user's".into()),
        ]
    );
}

#[test]
fn outside_a_repository_only_the_directory_itself_is_looked_in() {
    let dir = tempfile::tempdir().unwrap();
    let below = dir.path().join("work");
    skill(
        &dir.path().join(".agents/skills"),
        "above",
        "not reached",
        "",
    );
    skill(&below.join(".agents/skills"), "here", "reached", "");
    let found = find(&Prompting::new(None, vec![below.clone()]), &below);
    assert_eq!(names(&found), [("here".into(), "reached".into())]);
}

#[test]
fn a_repository_and_a_worktree_of_it_list_their_skills_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let tree = dir.path().join("tree");
    let home = dir.path().join("home");
    let gitdir = repo.join(".git/worktrees/tree");
    fs::create_dir_all(&gitdir).unwrap();
    fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    fs::create_dir_all(tree.join("app")).unwrap();
    fs::create_dir_all(repo.join("app")).unwrap();
    fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    for top in [&repo, &tree] {
        skill(&top.join(".agents/skills"), "deploy", "the top's", "");
        skill(
            &top.join("app/.horizon/skills"),
            "review",
            "the level's",
            "",
        );
    }
    skill(&home.join(".agents/skills"), "notes", "the user's", "");
    let prompting = Prompting::new(Some(home.clone()), vec![repo.clone()]);
    let listed = |root: &Path| section(&find(&prompting, root), root, None).unwrap();

    let at_top = listed(&repo);
    assert_eq!(listed(&tree), at_top);
    assert!(
        at_top.contains("the top's (.agents/skills/deploy)"),
        "{at_top}"
    );
    // A level below where the session works is not looked in.
    assert!(!at_top.contains("the level's"), "{at_top}");
    // The user's is outside the project: its whole path.
    let notes = home.canonicalize().unwrap().join(".agents/skills/notes");
    assert!(
        at_top.contains(&format!("the user's ({})", notes.display())),
        "{at_top}"
    );

    // From a level below, the top's skill is a level up.
    let below = listed(&repo.join("app"));
    assert_eq!(listed(&tree.join("app")), below);
    assert!(
        below.contains("the level's (.horizon/skills/review)"),
        "{below}"
    );
    assert!(
        below.contains("the top's (../.agents/skills/deploy)"),
        "{below}"
    );
}

fn entry(name: &str, description: &str) -> Skill {
    Skill {
        kind: SkillKind::Filesystem,
        name: name.to_string(),
        description: description.to_string(),
        content: String::new(),
        path: format!("/skills/{name}"),
        global: false,
        writable: false,
        supporting_files: Vec::new(),
        properties: HashMap::new(),
    }
}

#[test]
fn the_listing_cuts_descriptions_then_leaves_skills_out_to_fit_the_window() {
    assert_eq!(section(&[], Path::new("/work"), Some(100_000)), None);
    let skills: Vec<_> = (0..40)
        .map(|at| entry(&format!("skill-{at:02}"), &"long words ".repeat(30)))
        .collect();
    let roomy = section(&skills, Path::new("/work"), Some(1_000_000)).unwrap();
    assert!(roomy.contains(&"long words ".repeat(29)), "{roomy}");
    assert!(roomy.contains("skill-39"));
    // 2% of 100,000 tokens: 8,000 characters.
    let cut = section(&skills, Path::new("/work"), Some(100_000)).unwrap();
    assert!(cut.len() <= 8_000, "{}", cut.len());
    assert!(cut.contains("skill-39") && cut.contains('…'), "{cut}");
    let tight = section(&skills, Path::new("/work"), Some(40_000)).unwrap();
    assert!(tight.len() <= 3_200, "{}", tight.len());
    assert!(tight.contains("skill-00") && !tight.contains("skill-39"));
    assert!(tight.contains("more skills are not listed"), "{tight}");
    // An unknown window: 8,000 characters.
    assert!(section(&skills, Path::new("/work"), None).unwrap().len() <= 8_000);
}

/// Writes `text` as the `SKILL.md` of `dir`.
fn skill_file(dir: &Path, text: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("SKILL.md"), text).unwrap();
}

#[test]
fn a_value_with_a_colon_in_it_is_read_quoted_and_a_file_that_still_does_not_read_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join(".agents/skills");
    skill_file(
        &place.join("gui"),
        "---\nname: gui\ndescription: Check a view. Trigger words: verify, \
         it's 'quoted'\n---\nBody.\n",
    );
    skill_file(
        &place.join("broken"),
        "---\nname: broken\ndescription: [never closed\n---\n",
    );
    skill_file(&place.join("nameless"), "---\ndescription: who\n---\n");
    skill_file(&place.join("bare"), "No frontmatter.\n");

    let scan = scan(
        &Prompting::new(None, vec![dir.path().to_path_buf()]),
        dir.path(),
    );
    assert_eq!(
        names(&scan.skills),
        [(
            "gui".into(),
            "Check a view. Trigger words: verify, it's 'quoted'".into()
        )]
    );
    assert_eq!(scan.skills[0].content, "Body.");
    let unread: Vec<(String, &str)> = (scan.unread.iter())
        .map(|unread| {
            let dir = unread.path.parent().unwrap().file_name().unwrap();
            (dir.to_string_lossy().into_owned(), unread.why.as_str())
        })
        .collect();
    assert_eq!(unread.len(), 3, "{unread:?}");
    assert!(unread[0].0 == "bare" && unread[0].1.contains("no frontmatter"));
    assert!(unread[1].0 == "broken" && unread[1].1.contains("not YAML"));
    assert!(unread[2].0 == "nameless" && unread[2].1.contains("no `name`"));
}

#[test]
fn skills_are_looked_for_within_bounds_past_hidden_directories_and_not_inside_a_skill() {
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join(".agents/skills");
    skill(&place.join("team/tools"), "grouped", "in a group", "");
    skill(&place.join("a/b/c/d/e"), "deepest", "six levels down", "");
    skill(
        &place.join("a/b/c/d/e/f"),
        "deeper",
        "seven levels down",
        "",
    );
    skill(
        &place.join(".staging"),
        "hidden",
        "in a hidden directory",
        "",
    );
    skill(&place.join("node_modules"), "module", "in node_modules", "");
    skill(&place, "outer", "holds another", "");
    skill(&place.join("outer/inner"), "inner", "inside a skill", "");
    fs::write(place.join("outer/notes.md"), "notes").unwrap();

    let found = find(
        &Prompting::new(None, vec![dir.path().to_path_buf()]),
        dir.path(),
    );
    assert_eq!(
        names(&found),
        [
            ("deepest".into(), "six levels down".into()),
            ("grouped".into(), "in a group".into()),
            ("outer".into(), "holds another".into()),
        ]
    );
    let outer = found.iter().find(|skill| skill.name == "outer").unwrap();
    let files: Vec<&str> = (outer.supporting_files.iter())
        .map(|file| file.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(files, ["notes.md"]);
}
