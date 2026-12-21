//! No test code embeds the checkout's path at compile time: that makes the
//! compile cache miss in every new worktree (commit 5703ed7c).

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

mod support;

#[test]
fn test_code_does_not_embed_the_checkout_path() {
    let root = support::package_dir();
    // Assembled here so this file does not contain the text it looks for.
    let name = ["CARGO", "MANIFEST", "DIR"].join("_");
    let needle = format!("{}!(\"{name}\")", "env");
    let mut found = Vec::new();
    search(&root, &root, &needle, &mut found);
    found.sort();
    assert!(
        found.is_empty(),
        "test code embeds the checkout's path at compile time with {needle}:\n{}\n\
         the compile cache misses in every new worktree (commit 5703ed7c);\n\
         use support::package_dir() in the root tests, \
         std::env::var(\"CARGO_MANIFEST_DIR\") elsewhere",
        found
            .iter()
            .map(|(path, line)| format!("  {}:{line}", path.display()))
            .collect::<Vec<_>>()
            .join("\n"),
    );
}

fn search(directory: &Path, root: &Path, needle: &str, found: &mut Vec<(PathBuf, usize)>) {
    for entry in std::fs::read_dir(directory).expect("a directory of the repository") {
        let entry = entry.expect("a directory entry");
        let path = entry.path();
        let file_type = entry.file_type().expect("a file type");
        if file_type.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "target" || name.starts_with('.') {
                continue;
            }
            search(&path, root, needle, found);
        } else if file_type.is_file()
            && path.extension() == Some(OsStr::new("rs"))
            && is_test_code(path.strip_prefix(root).expect("a path under the package"))
        {
            let text = std::fs::read_to_string(&path).expect("a Rust source file");
            for (index, line) in text.lines().enumerate() {
                if line.contains(needle) {
                    let relative = path.strip_prefix(root).expect("a path under the package");
                    found.push((relative.to_path_buf(), index + 1));
                }
            }
        }
    }
}

fn is_test_code(relative: &Path) -> bool {
    let in_test_directory = relative.components().any(|component| {
        matches!(
            component,
            Component::Normal(name) if name == "tests" || name == "benches"
        )
    });
    in_test_directory || relative.file_name() == Some(OsStr::new("tests.rs"))
}
