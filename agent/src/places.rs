//! Where the agent keeps its sessions' records.

use std::path::PathBuf;

/// The directory of the sessions' records: `HORIZON_AGENT_SESSIONS_DIR`
/// when it is set, else `horizon/agent` under the data home
/// (`HORIZON_DATA_HOME`, else `XDG_DATA_HOME`, else `~/.local/share`).
/// `var` reads the environment.
pub(crate) fn sessions_dir(var: impl Fn(&str) -> Option<String>) -> PathBuf {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    if let Some(dir) = set("HORIZON_AGENT_SESSIONS_DIR") {
        return PathBuf::from(dir);
    }
    let data_home = (set("HORIZON_DATA_HOME").or_else(|| set("XDG_DATA_HOME")))
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    data_home.join("horizon").join("agent")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            (pairs.iter())
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn the_sessions_dir_is_named_or_under_the_data_home() {
        assert_eq!(
            sessions_dir(env(&[
                ("HORIZON_AGENT_SESSIONS_DIR", "/s"),
                ("XDG_DATA_HOME", "/x")
            ])),
            PathBuf::from("/s")
        );
        assert_eq!(
            sessions_dir(env(&[("HORIZON_DATA_HOME", "/h"), ("XDG_DATA_HOME", "/x")])),
            PathBuf::from("/h/horizon/agent")
        );
        assert_eq!(
            sessions_dir(env(&[("XDG_DATA_HOME", "/x"), ("HOME", "/home/a")])),
            PathBuf::from("/x/horizon/agent")
        );
        assert_eq!(
            sessions_dir(env(&[("HOME", "/home/a")])),
            PathBuf::from("/home/a/.local/share/horizon/agent")
        );
    }
}
