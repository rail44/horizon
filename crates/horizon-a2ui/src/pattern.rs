//! The patterns of A2UI's `regex` function: its dialect, a subset of
//! ECMAScript's, read into the engine's own syntax.
//!
//! A2UI has a pattern that could backtrack without end refused before it is
//! matched, by its shape, for engines that have no other bound. This one
//! counts its steps and gives up, so any pattern of the dialect is taken.

use fancy_regex::{Regex, RegexBuilder};

/// The longest pattern, and the longest value matched, in characters.
const LONGEST_PATTERN: usize = 256;
const LONGEST_VALUE: usize = 4096;
/// How many steps back a match may take.
const STEPS: usize = 1_000_000;

const WORD: &str = "[A-Za-z0-9_]";

/// Whether `pattern` matches somewhere in `value`; why not, for a pattern
/// that is not one of the dialect.
pub fn matches(pattern: &str, value: &str) -> Result<bool, String> {
    let regex = read(pattern)?;
    if value.chars().count() > LONGEST_VALUE {
        return Ok(false);
    }
    // (One that would take too long matches nothing.)
    Ok(regex.is_match(value).unwrap_or(false))
}

/// `pattern` as the engine has it.
pub fn read(pattern: &str) -> Result<Regex, String> {
    if pattern.chars().count() > LONGEST_PATTERN {
        return Err(format!(
            "PATTERN_TOO_LONG: a pattern has at most {LONGEST_PATTERN} characters"
        ));
    }
    RegexBuilder::new(&translated(pattern)?)
        .backtrack_limit(STEPS)
        .build()
        .map_err(|error| format!("Invalid pattern `{pattern}`: {error}"))
}

fn translated(pattern: &str) -> Result<String, String> {
    let unsupported = |what: &str| {
        Err(format!(
            "UNSUPPORTED_SYNTAX: `{what}` is not in A2UI's patterns (no backreferences, \
             lookbehind, named groups, inline flags or \\p)"
        ))
    };
    let mut written = String::new();
    let mut rest = pattern.chars().peekable();
    let mut in_class = false;
    while let Some(next) = rest.next() {
        match next {
            '\\' => {
                let escaped = rest.next().unwrap_or('\\');
                match escaped {
                    'd' => written.push_str(if in_class { "0-9" } else { "[0-9]" }),
                    'D' => written.push_str("[^0-9]"),
                    'w' => written.push_str(if in_class { "A-Za-z0-9_" } else { WORD }),
                    'W' => written.push_str("[^A-Za-z0-9_]"),
                    's' | 'S' => {
                        // (ECMAScript's white space has U+FEFF too.)
                        written.push_str(if escaped == 's' { "[" } else { "[^" });
                        written.push_str(r"\s\x{FEFF}]");
                    }
                    'b' if in_class => written.push_str(r"\x08"),
                    'b' => written
                        .push_str(&format!("(?:(?<={WORD})(?!{WORD})|(?<!{WORD})(?={WORD}))")),
                    'B' => written
                        .push_str(&format!("(?:(?<={WORD})(?={WORD})|(?<!{WORD})(?!{WORD}))")),
                    't' | 'n' | 'v' | 'f' | 'r' => written.extend(['\\', escaped]),
                    '0' if !rest.peek().is_some_and(char::is_ascii_digit) => {
                        written.push_str(r"\x00");
                    }
                    'x' | 'u' => {
                        let code: String = match (escaped, rest.next_if_eq(&'{')) {
                            ('u', Some(_)) => (&mut rest).take_while(|next| *next != '}').collect(),
                            ('u', None) => (&mut rest).take(4).collect(),
                            (_, _) => (&mut rest).take(2).collect(),
                        };
                        written.push_str(&format!(r"\x{{{code}}}"));
                    }
                    other if other.is_ascii_alphanumeric() => {
                        return unsupported(&format!("\\{other}"));
                    }
                    other => written.extend(['\\', other]),
                }
            }
            '[' if !in_class => {
                in_class = true;
                written.push('[');
            }
            // (The engine's classes nest and have operators of their own.)
            '[' | '&' | '~' if in_class => written.extend(['\\', next]),
            ']' if in_class => {
                in_class = false;
                written.push(']');
            }
            _ if in_class => written.push(next),
            '.' => written.push_str(r"[^\n\r\x{2028}\x{2029}]"),
            '^' => written.push_str(r"\A"),
            '$' => written.push_str(r"\z"),
            '(' if rest.next_if_eq(&'?').is_some() => match rest.next() {
                Some(kind @ (':' | '=' | '!')) => written.extend(['(', '?', kind]),
                other => return unsupported(&format!("(?{}", other.unwrap_or_default())),
            },
            _ => written.push(next),
        }
    }
    Ok(written)
}
