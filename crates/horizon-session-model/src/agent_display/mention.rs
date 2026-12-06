//! A file named after an `@` in the composer: which part of what is typed
//! is its path so far, the files that match it, and what the composer
//! holds once one is picked.

/// What follows the `@` the last word of `typed` begins with, while it is
/// a path being typed: up to the end, with no whitespace in it.
pub fn typed_path(typed: &str) -> Option<&str> {
    let word = typed.rsplit(char::is_whitespace).next()?;
    word.strip_prefix('@')
}

/// Those of `paths` that hold `typed`, as case goes unminded, `most` of
/// them at most: those whose file's name begins with it first, then those
/// whose name holds it, then the rest, each kind in the order given.
pub fn matching(paths: &[String], typed: &str, most: usize) -> Vec<String> {
    let typed = typed.to_lowercase();
    let mut kinds: [Vec<&String>; 3] = Default::default();
    for path in paths {
        let lower = path.to_lowercase();
        if !lower.contains(&typed) {
            continue;
        }
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        let kind = match (name.starts_with(&typed), name.contains(&typed)) {
            (true, _) => 0,
            (false, true) => 1,
            (false, false) => 2,
        };
        // (No kind needs more than all that is shown.)
        if kinds[kind].len() < most {
            kinds[kind].push(path);
        }
    }
    (kinds.into_iter().flatten()).take(most).cloned().collect()
}

/// What the composer holds once `path` is picked: what was typed with the
/// `@` and what followed it replaced by the path, and a space after it.
pub fn completed(typed: &str, path: &str) -> String {
    let kept = match typed_path(typed) {
        Some(partial) => &typed[..typed.len() - partial.len() - 1],
        None => typed,
    };
    format!("{kept}{path} ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn the_last_word_is_a_path_while_it_begins_with_an_at() {
        assert_eq!(typed_path("@"), Some(""));
        assert_eq!(typed_path("look at @src/ma"), Some("src/ma"));
        assert_eq!(typed_path("look\n@a"), Some("a"));
        assert_eq!(typed_path("look at @src/main.rs "), None);
        assert_eq!(typed_path("mail me@example.test"), None);
        assert_eq!(typed_path(""), None);
    }

    #[test]
    fn names_that_begin_with_what_is_typed_come_first_then_names_then_paths() {
        let all = paths(&[
            "src/workspace/mod.rs",
            "docs/workspace.md",
            "src/my_workspace.rs",
            "README.md",
        ]);
        assert_eq!(
            matching(&all, "Work", 10),
            paths(&[
                "docs/workspace.md",
                "src/my_workspace.rs",
                "src/workspace/mod.rs"
            ])
        );
        assert_eq!(matching(&all, "work", 2).len(), 2);
        assert_eq!(matching(&all, "", 10), all);
    }

    #[test]
    fn a_picked_path_takes_the_place_of_what_was_typed_after_the_at() {
        assert_eq!(
            completed("compare with @work", "src/workspace/mod.rs"),
            "compare with src/workspace/mod.rs "
        );
        assert_eq!(completed("@", "a.rs"), "a.rs ");
    }
}
