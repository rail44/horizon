//! The shell a new terminal runs: the user's login shell.

use nix::unistd::{User, getuid};

/// The user's shell in the password database, else `/bin/sh`.
///
/// Read there rather than from `SHELL`, which is only what Horizon's own
/// environment inherited from whatever started it: Horizon started from
/// another program's shell (an agent's `bash` tool, say) would otherwise
/// open every terminal in that program's shell.
pub fn login_shell() -> String {
    password_shell().unwrap_or_else(|| "/bin/sh".to_string())
}

/// The shell this user's entry in the password database names, where the
/// entry exists, names one, and the name is UTF-8.
fn password_shell() -> Option<String> {
    let entry = User::from_uid(getuid()).ok().flatten()?;
    let shell = entry.shell.to_str()?;
    (!shell.is_empty()).then(|| shell.to_string())
}

#[cfg(test)]
mod tests {
    use super::login_shell;

    #[test]
    fn the_login_shell_is_the_one_in_the_password_database() {
        // SAFETY: `getuid` takes nothing and cannot fail.
        let uid = unsafe { libc::getuid() }.to_string();
        let entry = std::process::Command::new("getent")
            .args(["passwd", &uid])
            .output()
            .expect("getent runs");
        let entry = String::from_utf8(entry.stdout).unwrap();
        let shell = entry.trim_end().rsplit(':').next().unwrap();
        assert_eq!(login_shell(), shell);
    }
}
