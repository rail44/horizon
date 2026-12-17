//! What encoding a page's bytes are in: what its byte order mark says,
//! else what it declares in a `<meta>`, else UTF-8. (What the server says
//! of it is in a header, which the program is not shown.)

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

/// How far into a page its declaration is looked for, as browsers do.
const LOOKED_AT: usize = 1024;

/// The encoding of the page `bytes` are.
pub fn encoding_of(bytes: &[u8]) -> &'static Encoding {
    match Encoding::for_bom(bytes) {
        Some((encoding, _)) => encoding,
        None => declared(bytes).unwrap_or(UTF_8),
    }
}

/// `bytes` as text: in what their own byte order mark says, else in
/// `encoding`.
pub fn decoded(bytes: &[u8], encoding: &'static Encoding) -> String {
    encoding.decode(bytes).0.into_owned()
}

/// What the first `<meta>` to name an encoding names.
fn declared(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = bytes[..bytes.len().min(LOOKED_AT)].to_ascii_lowercase();
    let mut rest = &head[..];
    while let Some(at) = found(rest, b"<") {
        rest = &rest[at..];
        if rest.starts_with(b"<!--") {
            rest = &rest[found(rest, b"-->")?..];
            continue;
        }
        let end = found(rest, b">").unwrap_or(rest.len());
        let (tag, after) = rest.split_at(end);
        if let Some(attributes) = tag.strip_prefix(b"<meta")
            && let Some(encoding) = charset(attributes)
        {
            // (What was read as ASCII to here is in neither.)
            let wide = encoding == UTF_16LE || encoding == UTF_16BE;
            return Some(if wide { UTF_8 } else { encoding });
        }
        rest = after;
    }
    None
}

/// The encoding after `charset=` in a tag's attributes: in one of its own,
/// or in `content`.
fn charset(mut attributes: &[u8]) -> Option<&'static Encoding> {
    const NAME: &[u8] = b"charset";
    while let Some(at) = found(attributes, NAME) {
        attributes = attributes[at + NAME.len()..].trim_ascii_start();
        let Some(value) = attributes.strip_prefix(b"=") else {
            continue;
        };
        let label = (value.split(|byte| matches!(byte, b'"' | b'\'' | b';' | b'/')))
            .flat_map(|part| part.split(u8::is_ascii_whitespace))
            .find(|part| !part.is_empty());
        if let Some(encoding) = label.and_then(Encoding::for_label) {
            return Some(encoding);
        }
    }
    None
}

fn found(within: &[u8], what: &[u8]) -> Option<usize> {
    within.windows(what.len()).position(|here| here == what)
}
