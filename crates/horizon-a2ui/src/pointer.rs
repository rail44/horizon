//! Where something is in a surface's data: JSON Pointers as A2UI writes
//! them (RFC 6901, with slashes collapsed and relative paths), and the
//! data read and written there.

use serde_json::Value;

/// The highest index written to in a list: one past it is refused, for a
/// single write not to fill memory.
const LAST_INDEX: usize = 10_000;

/// `path` as it is compared and joined: one slash between segments, none at
/// the end, the root as `/`.
pub fn normalized(path: &str) -> String {
    let mut written = String::with_capacity(path.len() + 1);
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        written.push('/');
        written.push_str(segment);
    }
    match written.is_empty() {
        true => "/".to_string(),
        false => written,
    }
}

/// The absolute path `path` is where paths are relative to `scope`.
pub fn resolved(path: &str, scope: &str) -> String {
    match path {
        "" | "." => normalized(scope),
        path if path.starts_with('/') => normalized(path),
        path => normalized(&format!("{scope}/{path}")),
    }
}

/// Whether every `~` in `path` begins an escape, as RFC 6901 has it.
pub fn is_written_well(path: &str) -> bool {
    path.split('~')
        .skip(1)
        .all(|after| after.starts_with(['0', '1']))
}

fn segments(path: &str) -> impl Iterator<Item = String> + '_ {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
}

/// A list's index as a segment writes it: digits, with no zero in front.
fn index(segment: &str) -> Option<usize> {
    let digits = segment.bytes().all(|byte| byte.is_ascii_digit());
    (digits && (segment == "0" || !segment.starts_with('0')))
        .then(|| segment.parse().ok())
        .flatten()
}

/// What `data` holds at the absolute `path`.
pub fn get<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
    segments(path).try_fold(data, |at, segment| match at {
        Value::Object(map) => map.get(&segment),
        Value::Array(list) => list.get(index(&segment)?),
        _ => None,
    })
}

/// Puts `value` in `data` at the absolute `path`, making what is missing on
/// the way: a list where the next segment is an index, else an object.
pub fn set(data: &mut Value, path: &str, value: Value) -> Result<(), String> {
    let segments: Vec<String> = segments(path).collect();
    let mut at = data;
    for segment in &segments {
        if at.is_null() {
            *at = match index(segment) {
                Some(_) => Value::Array(Vec::new()),
                None => Value::Object(Default::default()),
            };
        }
        at = match at {
            Value::Object(map) => map.entry(segment.clone()).or_insert(Value::Null),
            Value::Array(list) => {
                let index = index(segment).ok_or_else(|| {
                    format!("Cannot set path {path}: non-numeric segment `{segment}` in a list")
                })?;
                if index > LAST_INDEX {
                    return Err(format!(
                        "Cannot set path {path}: a list's last index is {LAST_INDEX}"
                    ));
                }
                if index >= list.len() {
                    list.resize(index + 1, Value::Null);
                }
                &mut list[index]
            }
            _ => {
                return Err(format!(
                    "Cannot set path {path}: `{segment}` is under a value that is neither an \
                     object nor a list"
                ));
            }
        };
    }
    *at = value;
    Ok(())
}

/// Takes away what `data` holds at the absolute `path`, if anything: a key
/// goes, an item of a list becomes null, and the root an empty object.
pub fn remove(data: &mut Value, path: &str) {
    let mut segments: Vec<String> = segments(path).collect();
    let Some(last) = segments.pop() else {
        *data = Value::Object(Default::default());
        return;
    };
    let within = segments.iter().try_fold(data, |at, segment| match at {
        Value::Object(map) => map.get_mut(segment),
        Value::Array(list) => list.get_mut(index(segment)?),
        _ => None,
    });
    match within {
        Some(Value::Object(map)) => _ = map.remove(&last),
        Some(Value::Array(list)) => {
            if let Some(item) = index(&last).and_then(|index| list.get_mut(index)) {
                *item = Value::Null;
            }
        }
        _ => {}
    }
}
