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

fn names(skills: &[SourceEntry]) -> Vec<(String, String)> {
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

fn entry(name: &str, description: &str) -> SourceEntry {
    serde_json::from_value(serde_json::json!({
        "type": "skill",
        "name": name,
        "description": description,
        "content": "",
        "path": format!("/skills/{name}"),
        "global": false,
    }))
    .unwrap()
}

#[test]
fn the_listing_cuts_descriptions_then_leaves_skills_out_to_fit_the_window() {
    assert_eq!(section(&[], Some(100_000)), None);
    let skills: Vec<_> = (0..40)
        .map(|at| entry(&format!("skill-{at:02}"), &"long words ".repeat(30)))
        .collect();
    let roomy = section(&skills, Some(1_000_000)).unwrap();
    assert!(roomy.contains(&"long words ".repeat(29)), "{roomy}");
    assert!(roomy.contains("skill-39"));
    // 2% of 100,000 tokens: 8,000 characters.
    let cut = section(&skills, Some(100_000)).unwrap();
    assert!(cut.len() <= 8_000, "{}", cut.len());
    assert!(cut.contains("skill-39") && cut.contains('…'), "{cut}");
    let tight = section(&skills, Some(40_000)).unwrap();
    assert!(tight.len() <= 3_200, "{}", tight.len());
    assert!(tight.contains("skill-00") && !tight.contains("skill-39"));
    assert!(tight.contains("more skills are not listed"), "{tight}");
    // An unknown window: 8,000 characters.
    assert!(section(&skills, None).unwrap().len() <= 8_000);
}
