//! The over-broad-tree rule for filesystem grants: a tree a session's
//! contained calls may use beyond their workspace must not widen into what
//! the sandbox exists to protect, and this process's `$HOME` for the
//! callers that expand `~` and pass it in.

use std::path::{Path, PathBuf};

/// Directories that must never be handed out as a writable tree, however a
/// caller arrived at them. Matched *exactly*: `/usr` is refused,
/// `/usr/local/share/some-project` is not. Granting one of these as a tree
/// would put the sandbox's whole reason for existing inside the grant. Each
/// OS has its own list: the paths a tree grant can name differ (macOS'
/// `/tmp` is `/private/tmp`).
#[cfg(not(target_os = "macos"))]
const SYSTEM_ROOTS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/home", "/lib", "/lib32", "/lib64", "/libexec", "/mnt",
    "/opt", "/proc", "/root", "/run", "/sbin", "/srv", "/sys", "/tmp", "/usr", "/var",
];

#[cfg(target_os = "macos")]
const SYSTEM_ROOTS: &[&str] = &[
    "/",
    "/Applications",
    "/Library",
    "/Network",
    "/System",
    "/Users",
    "/Volumes",
    "/bin",
    "/cores",
    "/dev",
    "/opt",
    "/sbin",
    "/usr",
    // The firmlinks to /private and their targets, which canonical paths name.
    "/etc",
    "/tmp",
    "/var",
    "/private",
    "/private/etc",
    "/private/tmp",
    "/private/var",
];

/// macOS' per-user temporary and cache directories,
/// `/private/var/folders/<a>/<b>/{T,C,0,X}`: each account's equivalent of
/// `/tmp`. The directory itself and its ancestors are over-broad; what lies
/// inside it is grantable, as below `/tmp`.
#[cfg(target_os = "macos")]
fn is_per_user_temp_root(path: &Path) -> bool {
    ["/private/var/folders", "/var/folders"].iter().any(|base| {
        path.starts_with(base) && path.components().count() <= base.matches('/').count() + 4
    })
}

/// Whether `path` is too broad to ever be a writable directory-tree grant:
/// the filesystem root, one of [`SYSTEM_ROOTS`] (on macOS also a per-user
/// temporary directory or one of its ancestors), or `home` itself. A
/// relative path is refused too -- only canonical absolute paths are
/// enforceable.
///
/// `home` is threaded in rather than read from the environment here so the
/// rule stays a pure function: the caller that checks
/// `[[grants.project]] trees` (`agent/src/config/grants/resolution.rs`)
/// tests it without depending on the developer's real `$HOME`.
pub fn is_overbroad_tree(path: &Path, home: Option<&Path>) -> bool {
    if !path.is_absolute() {
        return true;
    }
    if home.is_some_and(|home| !home.as_os_str().is_empty() && path == home) {
        return true;
    }
    #[cfg(target_os = "macos")]
    if is_per_user_temp_root(path) {
        return true;
    }
    SYSTEM_ROOTS.iter().any(|root| path == Path::new(root))
}

/// This process's `$HOME`, for the callers that expand `~` and check the
/// over-broad-tree rule against it (`agent/src/config.rs`).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- the over-broad-tree clamp ----------------------------------------

    #[test]
    fn the_filesystem_root_home_and_system_roots_are_never_writable_trees() {
        let home = PathBuf::from("/home/someone");
        #[cfg(not(target_os = "macos"))]
        let refused_here = ["/home", "/proc", "/run"];
        #[cfg(target_os = "macos")]
        let refused_here = ["/Users", "/Library", "/private/tmp"];
        for refused in ["/", "/home/someone", "/usr", "/etc", "/var", "/tmp"]
            .into_iter()
            .chain(refused_here)
        {
            assert!(
                is_overbroad_tree(Path::new(refused), Some(&home)),
                "{refused} must be refused as a writable tree"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_per_user_temp_directory_and_its_ancestors_are_never_writable_trees() {
        for refused in [
            "/private/var/folders",
            "/private/var/folders/jw",
            "/private/var/folders/jw/95t21_s11g5c2l_g360k4kf80000gn",
            "/private/var/folders/jw/95t21_s11g5c2l_g360k4kf80000gn/T",
            "/var/folders/jw/95t21_s11g5c2l_g360k4kf80000gn/T",
        ] {
            assert!(
                is_overbroad_tree(Path::new(refused), None),
                "{refused} must be refused as a writable tree"
            );
        }
        assert!(!is_overbroad_tree(
            Path::new("/private/var/folders/jw/95t21_s11g5c2l_g360k4kf80000gn/T/horizon-scratch"),
            None
        ));
    }

    #[test]
    fn a_directory_below_a_system_root_or_home_is_grantable() {
        let home = PathBuf::from("/home/someone");
        for allowed in [
            "/home/someone/.cargo",
            "/home/someone/src/project",
            "/usr/local/share/project",
            "/tmp/horizon-scratch",
        ] {
            assert!(
                !is_overbroad_tree(Path::new(allowed), Some(&home)),
                "{allowed} must stay grantable"
            );
        }
    }

    #[test]
    fn a_relative_path_is_never_grantable_as_a_tree() {
        assert!(is_overbroad_tree(Path::new("relative/dir"), None));
    }

    #[test]
    fn an_absent_home_does_not_accidentally_match_an_empty_path() {
        assert!(!is_overbroad_tree(Path::new("/home/someone"), None));
        assert!(!is_overbroad_tree(
            Path::new("/home/someone"),
            Some(Path::new(""))
        ));
    }
}
