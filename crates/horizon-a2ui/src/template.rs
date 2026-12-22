//! What a `formatString` template says: text, with `${...}` in it for a
//! path of the data, a call of a function, or a literal.
//!
//! What is in one is read as the expression it stands for, in the form a
//! component's property has it: `{"@path": ...}`, `{"@call": ..., "args":
//! ...}`, or the value itself.

use std::iter::Peekable;
use std::str::Chars;

use serde_json::{Map, Number, Value, json};
use unicode_ident::{is_xid_continue, is_xid_start};

/// How deep an expression may be in others.
const DEPTH: usize = 100;

/// The parts of `template` in order.
pub fn parsed(template: &str) -> Result<Vec<Value>, String> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = template;
    while let Some(at) = rest.find("${") {
        // (`\${` is the two characters themselves.)
        if let Some(before) = rest[..at].strip_suffix('\\') {
            text.push_str(before);
            text.push_str("${");
            rest = &rest[at + 2..];
            continue;
        }
        text.push_str(&rest[..at]);
        if !text.is_empty() {
            parts.push(Value::String(std::mem::take(&mut text)));
        }
        let mut reader = Reader {
            rest: rest[at + 2..].chars().peekable(),
        };
        parts.push(reader.interpolated(1)?);
        rest = &rest[rest.len() - reader.rest.collect::<String>().len()..];
    }
    text.push_str(rest);
    if !text.is_empty() {
        parts.push(Value::String(text));
    }
    Ok(parts)
}

struct Reader<'a> {
    rest: Peekable<Chars<'a>>,
}

impl Reader<'_> {
    fn space(&mut self) {
        while self.rest.next_if(|next| next.is_whitespace()).is_some() {}
    }

    /// Whether `wanted` came next; it is past then.
    fn took(&mut self, wanted: char) -> bool {
        self.rest.next_if_eq(&wanted).is_some()
    }

    fn while_is(&mut self, is: impl Fn(char) -> bool) -> String {
        let mut taken = String::new();
        while let Some(next) = self.rest.next_if(|next| is(*next)) {
            taken.push(next);
        }
        taken
    }

    /// What is after `${`, and its `}`.
    fn interpolated(&mut self, depth: usize) -> Result<Value, String> {
        let value = self.expression(depth)?;
        self.space();
        match self.rest.next() {
            Some('}') => Ok(value),
            Some(other) => Err(format!("Unexpected characters in `${{...}}`: `{other}`")),
            None => Err("Unclosed interpolation: a `${` has no `}`".to_string()),
        }
    }

    fn expression(&mut self, depth: usize) -> Result<Value, String> {
        if depth > DEPTH {
            return Err(format!("Max recursion depth of {DEPTH} reached"));
        }
        self.space();
        match self.rest.peek() {
            Some('$') => {
                self.rest.next();
                match self.took('{') {
                    true => self.interpolated(depth + 1),
                    false => Err("Unexpected characters in `${...}`: `$`".to_string()),
                }
            }
            Some(&quote @ ('\'' | '"')) => {
                self.rest.next();
                self.string(quote)
            }
            Some(_) => self.word(depth),
            None => Err("Unclosed interpolation: a `${` has no `}`".to_string()),
        }
    }

    fn string(&mut self, quote: char) -> Result<Value, String> {
        let mut said = String::new();
        loop {
            match self.rest.next() {
                Some('\\') => match self.rest.next() {
                    Some('n') => said.push('\n'),
                    Some('t') => said.push('\t'),
                    Some('r') => said.push('\r'),
                    Some(other) => said.push(other),
                    None => break,
                },
                Some(next) if next == quote => return Ok(Value::String(said)),
                Some(next) => said.push(next),
                None => break,
            }
        }
        Err(format!(
            "Unclosed string in `${{...}}`: a {quote} is missing"
        ))
    }

    /// A number, a keyword, a path, or a call.
    fn word(&mut self, depth: usize) -> Result<Value, String> {
        if self.number_is_next() {
            return self.number();
        }
        let word = self.while_is(|next| is_xid_continue(next) || "/.-~@".contains(next));
        if word.is_empty() {
            let next = self.rest.peek().copied().unwrap_or_default();
            return Err(format!("Unexpected characters in `${{...}}`: `{next}`"));
        }
        self.space();
        if self.took('(') {
            let name = word.strip_prefix('@').unwrap_or(&word);
            if !is_name(name) {
                return Err(format!("Invalid function name `{word}`"));
            }
            let args = self.arguments(depth)?;
            return Ok(json!({ "@call": word, "args": args }));
        }
        Ok(match word.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            _ => json!({ "@path": word }),
        })
    }

    fn number_is_next(&self) -> bool {
        let mut ahead = self.rest.clone();
        ahead.next_if(|next| matches!(next, '+' | '-'));
        ahead.next_if_eq(&'.');
        ahead.next().is_some_and(|next| next.is_ascii_digit())
    }

    fn number(&mut self) -> Result<Value, String> {
        let mut written = String::new();
        written.extend(self.rest.next_if(|next| matches!(next, '+' | '-')));
        written.push_str(&self.while_is(|next| next.is_ascii_digit()));
        if self.took('.') {
            written.push('.');
            written.push_str(&self.while_is(|next| next.is_ascii_digit()));
        }
        let invalid = |written: &str| Err(format!("Invalid number literal `{written}`"));
        if let Some(e) = self.rest.next_if(|next| matches!(next, 'e' | 'E')) {
            written.push(e);
            written.extend(self.rest.next_if(|next| matches!(next, '+' | '-')));
            let power = self.while_is(|next| next.is_ascii_digit());
            if power.is_empty() {
                return invalid(&written);
            }
            written.push_str(&power);
        }
        if self.rest.peek() == Some(&'.') {
            return invalid(&format!("{written}."));
        }
        match written.parse::<f64>() {
            Ok(number) if number.is_infinite() => {
                Err(format!("Number literal `{written}` is out of range"))
            }
            Ok(number) => Ok(number_value(number)),
            Err(_) => invalid(&written),
        }
    }

    /// What is after a call's `(`, and its `)`.
    fn arguments(&mut self, depth: usize) -> Result<Map<String, Value>, String> {
        let mut args = Map::new();
        loop {
            self.space();
            if self.took(')') {
                return Ok(args);
            }
            let mut name = String::new();
            let starts = |next: &char| *next == '_' || is_xid_start(*next);
            if let Some(first) = self.rest.next_if(starts) {
                name.push(first);
                name.push_str(&self.while_is(is_xid_continue));
            }
            self.space();
            match (self.took(':'), name.is_empty()) {
                (true, false) => {}
                (true, true) => return Err("Expected argument name before ':'".to_string()),
                (false, _) => {
                    return Err(format!(
                        "Expected ':' after argument name `{name}`: a function's arguments are \
                         named, `name: value`"
                    ));
                }
            }
            let value = self.expression(depth + 1)?;
            args.insert(name, value);
            self.space();
            if !self.took(',') && self.rest.peek() != Some(&')') {
                return Err("Expected ')' after function arguments".to_string());
            }
        }
    }
}

/// Whether `name` can be a function's or an argument's (UAX 31).
fn is_name(name: &str) -> bool {
    let mut characters = name.chars();
    (characters.next()).is_some_and(|first| first == '_' || is_xid_start(first))
        && characters.all(is_xid_continue)
}

/// `number` as JSON has it: whole where it is.
pub(crate) fn number_value(number: f64) -> Value {
    const WHOLE: f64 = 9_007_199_254_740_992.0;
    match number.fract() == 0.0 && number.abs() < WHOLE {
        true => Value::from(number as i64),
        false => Number::from_f64(number).map_or(Value::Null, Value::Number),
    }
}
