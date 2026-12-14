//! A URI's parts as the text they stand for.

/// `text` with each `%XX` as the byte it stands for; as it is, where that
/// is not UTF-8.
pub(crate) fn unescaped(text: &str) -> String {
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
    fn each_escape_is_the_byte_it_stands_for() {
        assert_eq!(unescaped("a%20b%2Fc"), "a b/c");
        assert_eq!(unescaped("notes%20a.txt"), "notes a.txt");
        assert_eq!(unescaped("%e3%81%82"), "あ");
    }

    #[test]
    fn what_is_not_an_escape_is_the_text_as_it_is() {
        assert_eq!(unescaped("100%"), "100%");
        assert_eq!(unescaped("%zz%2"), "%zz%2");
        assert_eq!(unescaped("plain"), "plain");
    }

    #[test]
    fn a_byte_that_is_not_utf8_leaves_the_whole_text_as_it_is() {
        assert_eq!(unescaped("a%FFb"), "a%FFb");
        assert_eq!(unescaped("a%C3%28b"), "a%C3%28b");
    }
}
