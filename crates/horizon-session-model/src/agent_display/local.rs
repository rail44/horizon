//! A file on this machine that Markdown an agent wrote names, as a link's
//! target or an image's: its path, whether it is under the session's
//! directory, and whether it is an image a view draws.

/// The path of the file `target` names: a `file:` URI of this machine's,
/// an absolute path, or one from `directory`, the session's, where that is
/// known. None for what names no file here (another scheme, a fragment, a
/// path from a directory not known).
pub fn path(target: &str, directory: Option<&str>) -> Option<String> {
    let named = match target.strip_prefix("file://") {
        Some(rest) => {
            let (host, path) = rest.split_at(rest.find('/')?);
            if !(host.is_empty() || host == "localhost") {
                return None;
            }
            unescaped(path.split(['?', '#']).next().unwrap_or(path))
        }
        None if has_scheme(target) || target.starts_with('#') || target.is_empty() => return None,
        None => target.to_string(),
    };
    let whole = match (named.starts_with('/'), directory) {
        (true, _) => named,
        (false, Some(directory)) => format!("{directory}/{named}"),
        (false, None) => return None,
    };
    Some(plain(&whole))
}

/// Whether `path`, an absolute one made plain, is under `directory`.
pub fn within(path: &str, directory: &str) -> bool {
    let directory = plain(directory);
    path.strip_prefix(directory.trim_end_matches('/'))
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether the file at `path` is, by its name, an image a view draws.
pub fn is_image(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp"
        )
    })
}

/// The `file:` URL of the absolute `path`: each byte but the unreserved
/// ones and `/` as `%XX`.
pub fn url(path: &str) -> String {
    let mut written = String::from("file://");
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                written.push(byte as char);
            }
            other => written.push_str(&format!("%{other:02X}")),
        }
    }
    written
}

/// Whether `target` begins with a URI's scheme.
fn has_scheme(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    let mut letters = scheme.chars();
    letters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && letters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The absolute `path` with no `.` or `..` in it, and no `/` doubled: as
/// its text reads, no link on the disk followed.
fn plain(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `text` with each `%XX` as the byte it stands for; as it is, where that
/// is not UTF-8.
fn unescaped(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = (byte == b'%' && after.len() >= 2)
            .then(|| std::str::from_utf8(&after[..2]).ok())
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(escaped) => {
                bytes.push(escaped);
                rest = &after[2..];
            }
            None => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_names_a_file_here_by_a_uri_or_a_path() {
        let at = |target| path(target, Some("/w/repo"));
        assert_eq!(at("file:///tmp/a%20b.png").as_deref(), Some("/tmp/a b.png"));
        assert_eq!(
            at("file://localhost/tmp/a.png").as_deref(),
            Some("/tmp/a.png")
        );
        assert_eq!(at("file://elsewhere/tmp/a.png"), None);
        assert_eq!(at("/tmp/shot.png").as_deref(), Some("/tmp/shot.png"));
        assert_eq!(at("docs/a.png").as_deref(), Some("/w/repo/docs/a.png"));
        assert_eq!(at("./docs/../a.png").as_deref(), Some("/w/repo/a.png"));
        assert_eq!(at("../a.png").as_deref(), Some("/w/a.png"));
        for other in [
            "https://a.test/a.png",
            "mailto:a@b.test",
            "data:image/png;base64,AA",
            "#top",
            "",
        ] {
            assert_eq!(at(other), None, "{other}");
        }
        // A path from a directory nobody knows names nothing.
        assert_eq!(path("docs/a.png", None), None);
        assert_eq!(path("/tmp/a.png", None).as_deref(), Some("/tmp/a.png"));
    }

    #[test]
    fn a_file_is_under_a_directory_by_its_path_made_plain() {
        assert!(within("/w/repo/docs/a.png", "/w/repo"));
        assert!(within("/w/repo/a.png", "/w/repo/"));
        assert!(!within("/w/repo", "/w/repo"));
        assert!(!within("/w/repository/a.png", "/w/repo"));
        assert!(!within("/w/a.png", "/w/repo"));
        assert!(!within("/tmp/a.png", "/w/repo"));
    }

    #[test]
    fn an_image_is_told_by_its_name() {
        assert!(is_image("/tmp/Shot.PNG"));
        assert!(is_image("/tmp/a.b/c.jpeg"));
        assert!(!is_image("/tmp/a.png/notes"));
        assert!(!is_image("/tmp/notes.md"));
        assert_eq!(url("/tmp/a b.png"), "file:///tmp/a%20b.png");
    }
}
