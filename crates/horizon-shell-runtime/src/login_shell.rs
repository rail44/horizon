//! The shell a new terminal runs: the user's login shell.

use std::ffi::CStr;

/// The user's shell in the password database, else `/bin/sh`.
///
/// Read there rather than from `SHELL`, which is only what Horizon's own
/// environment inherited from whatever started it: Horizon started from
/// another program's shell (an agent's `bash` tool, say) would otherwise
/// open every terminal in that program's shell.
pub fn login_shell() -> String {
    password_shell().unwrap_or_else(|| "/bin/sh".to_string())
}

fn password_shell() -> Option<String> {
    let mut buffer = vec![0 as libc::c_char; 4096];
    // SAFETY: an all-zero `passwd` is a valid value of the plain C struct.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `getpwuid_r` writes the entry and the strings it points to
    // into `entry` and `buffer`, both alive for the call and after it, and
    // sets `found` to `&entry` or to null.
    let result = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if result != 0 || found.is_null() || entry.pw_shell.is_null() {
        return None;
    }
    // SAFETY: `pw_shell` points into `buffer`, at a NUL-terminated string.
    let shell = unsafe { CStr::from_ptr(entry.pw_shell) };
    let shell = shell.to_str().ok()?;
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
