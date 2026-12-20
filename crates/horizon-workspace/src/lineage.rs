//! How a session's directory is written short: what a session manager
//! lists.

/// Abbreviates `root` for a session's directory as a list shows it:
/// `~`-relative when `root` sits under `home`, else the full path. `home`
/// is resolved by the caller, so this reads neither the filesystem nor
/// `$HOME`.
pub fn abbreviate_directory(root: &std::path::Path, home: Option<&std::path::Path>) -> String {
    if let Some(home) = home
        && let Ok(relative) = root.strip_prefix(home)
    {
        return if relative.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", relative.display())
        };
    }
    root.display().to_string()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::abbreviate_directory;

    #[test]
    fn a_root_under_home_renders_home_relative() {
        assert_eq!(
            abbreviate_directory(
                Path::new("/home/user/scratch/notes"),
                Some(Path::new("/home/user")),
            ),
            "~/scratch/notes"
        );
    }

    #[test]
    fn a_root_equal_to_home_itself_renders_the_bare_tilde() {
        assert_eq!(
            abbreviate_directory(Path::new("/home/user"), Some(Path::new("/home/user"))),
            "~"
        );
    }

    #[test]
    fn a_root_not_under_home_falls_back_to_the_full_path() {
        assert_eq!(
            abbreviate_directory(
                Path::new("/mnt/data/project"),
                Some(Path::new("/home/user"))
            ),
            "/mnt/data/project"
        );
    }
}
