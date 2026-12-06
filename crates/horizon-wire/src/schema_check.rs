//! Merge-time classifier for the committed wire-schema artifact — the
//! mechanical half of `docs/remoc-adoption-design.md` §4's skew
//! discipline ("additive only", rule 3), and the successor to the four
//! hand-maintained `CONTRACT_VERSION` pin tests (§4 rule 4).
//!
//! The division of labor:
//!
//! - one `tests/wire_schema.rs` per wire-owning crate
//!   (`crates/horizon-terminal-core`, `crates/horizon-board`) regenerates
//!   that wire's schema from its live types and fails on any drift from the
//!   committed artifact (`schema/terminal-wire.json`,
//!   `schema/log-wire.json`), so every wire
//!   change is visible, reviewable text in its PR diff. The generators share
//!   [`sort_object_keys`] from this module so the artifacts stay
//!   mechanically comparable.
//! - `scripts/check-wire-schema.sh` (a step of the quality gate) feeds this
//!   module (through this crate's `check_wire_schema` example) the
//!   merge-base's copy of each artifact next to the current one;
//!   [`classify_schema_change`] then classifies every difference as
//!   *additive* (pass) or *reshape* (fail).
//!
//! What counts as additive, mirroring §4 rule 1:
//!
//! - a new definition, property, enum value, or `anyOf`/`oneOf` variant —
//!   provided new enum values and variants are **appended** (declaration
//!   order is wire-meaningful under index-based codecs like Postbag, the
//!   remoc target), and a new property is not also newly `required`;
//! - a new method in a hub's table (a top-level `*_hub` key: §4 rule 2's
//!   "new method"). The table is sorted, so it cannot show where in the
//!   rtc trait the method was declared: that it goes on the end, as an
//!   index-encoded request needs, is the trait's own rule;
//! - a dropped `required` entry (a field gaining `#[serde(default)]` is a
//!   pure receive-side loosening);
//! - annotation-only changes (`description`, `title`, `default`,
//!   `examples`, `deprecated`, `$comment`) — doc-comment editing must
//!   never read as a wire reshape.
//!
//! Everything else — removing or renaming anything, reordering or retyping,
//! new `required` entries, changed constraints — is a reshape, and fails
//! unless the same change bumps that artifact's protocol version (the
//! artifact embeds it as `x-session-protocol-version`; a differing value is
//! the §4 "explicit version-bump marker" that waves the whole diff through,
//! to be judged by the owner in review instead of by this classifier).
//!
//! The classifier itself knows nothing about which wire it is classifying —
//! it takes two JSON documents — which is why it lives here rather than
//! with any one hub's vocabulary.

use serde_json::{Map, Value};

/// The artifact key carrying the protocol version of the hub the artifact
/// documents — `horizon_terminal_core::wire::
/// TERMINAL_PROTOCOL_VERSION` in `terminal-wire.json`,
/// `horizon_board::wire::LOG_PROTOCOL_VERSION` in `log-wire.json`. A change to this
/// value between the two compared schemas is the explicit version-bump
/// marker that legitimizes an otherwise-forbidden reshape.
///
/// The key name is deliberately unchanged from the single-artifact era: the
/// split kept every inner key identical so the two documents stay
/// comparable, section for section, with the union that preceded them.
pub const PROTOCOL_VERSION_KEY: &str = "x-session-protocol-version";

/// Byte-stable artifact output independent of `serde_json`'s map ordering
/// (feature unification may switch it to insertion order): object keys are
/// sorted recursively; arrays keep their order (variant/`required` order is
/// meaningful).
pub fn sort_object_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (key, mut child) in entries {
                sort_object_keys(&mut child);
                map.insert(key, child);
            }
        }
        Value::Array(items) => {
            for item in items {
                sort_object_keys(item);
            }
        }
        _ => {}
    }
}

/// Annotation keys whose changes never affect what decodes on the wire.
const ANNOTATION_KEYS: [&str; 6] = [
    "$comment",
    "default",
    "deprecated",
    "description",
    "examples",
    "title",
];

/// The outcome of comparing two versions of the schema artifact. Every
/// difference lands in exactly one of the two buckets; an empty
/// `violations` means the change is additive and may land without a
/// version bump.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Classification {
    /// Human-readable descriptions of the additive changes found.
    pub additive: Vec<String>,
    /// Human-readable descriptions of the reshape violations found.
    pub violations: Vec<String>,
}

impl Classification {
    pub fn is_additive_only(&self) -> bool {
        self.violations.is_empty()
    }
}

/// Classifies every difference between two versions of the wire-schema
/// artifact as additive or reshape — see the module doc for the rules. If
/// the embedded [`PROTOCOL_VERSION_KEY`] differs between the two, the
/// change carries its version-bump marker and passes wholesale.
pub fn classify_schema_change(old: &Value, new: &Value) -> Classification {
    let mut result = Classification::default();
    let old_raw = old.get(PROTOCOL_VERSION_KEY);
    let new_raw = new.get(PROTOCOL_VERSION_KEY);
    match (old_raw, new_raw) {
        // Neither side carries a marker (pre-marker schemas, unit-test
        // fixtures): an ordinary diff, classified below.
        (None, None) => {}
        (Some(old_raw), Some(new_raw)) => {
            match (old_raw.as_u64(), new_raw.as_u64()) {
                // The one legitimate escape hatch: a strictly increasing
                // numeric version on both sides.
                (Some(old_version), Some(new_version)) if new_version > old_version => {
                    result.additive.push(format!(
                        "{PROTOCOL_VERSION_KEY} bumped ({old_version} -> {new_version}): \
                         version-bump marker present, reshapes are the owner's call in review"
                    ));
                    return result;
                }
                // Equal: an ordinary diff, classified below.
                (Some(old_version), Some(new_version)) if new_version == old_version => {}
                (Some(old_version), Some(new_version)) => {
                    result.violations.push(format!(
                        "{PROTOCOL_VERSION_KEY} went backwards ({old_version} -> \
                         {new_version}) (reshape; the marker only ever increases)"
                    ));
                    return result;
                }
                // Present but not a number on at least one side: a marker
                // that cannot be compared must never wave a diff through
                // -- the checker's own escape hatch was a blind spot
                // otherwise.
                _ => {
                    result.violations.push(format!(
                        "{PROTOCOL_VERSION_KEY} must be a number on both sides \
                         ({old_raw} -> {new_raw}) (reshape)"
                    ));
                    return result;
                }
            }
        }
        // The marker vanishing (or appearing from nothing) is itself a
        // reshape, not a legitimization.
        (Some(old_raw), None) => {
            result.violations.push(format!(
                "{PROTOCOL_VERSION_KEY} removed (was {old_raw}) (reshape; the marker never \
                 disappears)"
            ));
            return result;
        }
        (None, Some(new_raw)) => {
            result.violations.push(format!(
                "{PROTOCOL_VERSION_KEY} appeared ({new_raw}) without a predecessor (reshape; \
                 a marker appearing out of nowhere legitimizes nothing)"
            ));
            return result;
        }
    }
    diff_value("#", old, new, &mut result);
    result
}

fn diff_value(path: &str, old: &Value, new: &Value, out: &mut Classification) {
    if old == new {
        return;
    }
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => diff_object(path, old, new, out),
        _ => out
            .violations
            .push(format!("{path}: changed from `{old}` to `{new}` (reshape)")),
    }
}

/// Compares two objects member by member: a key only `old` has, a key both
/// have with different values, and a key only `new` has each follow their own
/// rule.
fn diff_object(
    path: &str,
    old: &Map<String, Value>,
    new: &Map<String, Value>,
    out: &mut Classification,
) {
    for (key, old_value) in old {
        match new.get(key) {
            None => diff_removed_key(path, key, out),
            Some(new_value) if new_value == old_value => {}
            Some(new_value) => diff_changed_key(path, key, old_value, new_value, out),
        }
    }
    for key in added_keys(old, new) {
        diff_added_key(path, key, out);
    }
}

/// A key `old` has and `new` does not: a dropped `required` entry (a field
/// gained `#[serde(default)]`) and an annotation are additive, anything else
/// is a reshape.
fn diff_removed_key(path: &str, key: &str, out: &mut Classification) {
    let child = format!("{path}/{key}");
    if key == "required" {
        out.additive
            .push(format!("{child}: every member became optional"));
    } else if ANNOTATION_KEYS.contains(&key) {
        out.additive.push(format!("{child}: annotation removed"));
    } else {
        out.violations.push(format!("{child}: removed (reshape)"));
    }
}

/// A key both objects have, with different values: each structural keyword
/// has its own rule, an annotation is additive, and anything else is a plain
/// value change.
fn diff_changed_key(
    path: &str,
    key: &str,
    old_value: &Value,
    new_value: &Value,
    out: &mut Classification,
) {
    let child = format!("{path}/{key}");
    match key {
        "properties" | "$defs" | "definitions" => diff_named_map(&child, old_value, new_value, out),
        // A hub's methods: one may be added, never removed.
        key if path == "#" && key.ends_with("_hub") => {
            diff_named_map(&child, old_value, new_value, out)
        }
        "required" => diff_required(&child, old_value, new_value, out),
        "enum" => diff_appended_values(&child, old_value, new_value, out),
        "anyOf" | "oneOf" => diff_appended_subschemas(&child, old_value, new_value, out),
        key if ANNOTATION_KEYS.contains(&key) => {
            out.additive.push(format!("{child}: annotation changed"));
        }
        _ => diff_value(&child, old_value, new_value, out),
    }
}

/// A key only `new` has: a brand-new structural keyword — including a
/// `required` array appearing where there was none — tightens or reshapes what
/// decodes; only annotations may appear freely.
fn diff_added_key(path: &str, key: &str, out: &mut Classification) {
    let child = format!("{path}/{key}");
    if ANNOTATION_KEYS.contains(&key) {
        out.additive.push(format!("{child}: annotation added"));
    } else {
        out.violations
            .push(format!("{child}: added constraint (reshape)"));
    }
}

/// The keys `new` has that `old` does not.
fn added_keys<'a>(
    old: &Map<String, Value>,
    new: &'a Map<String, Value>,
) -> impl Iterator<Item = &'a String> {
    new.keys().filter(|key| !old.contains_key(*key))
}

/// `properties` / `$defs`: entries may be added (a new field, a new named
/// type), never removed; surviving entries are recursed into. A new
/// property is only additive because a *newly required* one is caught by
/// [`diff_required`] (or by the added-`required`-keyword rule) on the same
/// object.
fn diff_named_map(path: &str, old: &Value, new: &Value, out: &mut Classification) {
    let (Value::Object(old), Value::Object(new)) = (old, new) else {
        out.violations.push(format!(
            "{path}: expected an object on both sides (reshape)"
        ));
        return;
    };
    for (key, old_value) in old {
        let child = format!("{path}/{key}");
        match new.get(key) {
            None => out.violations.push(format!("{child}: removed (reshape)")),
            Some(new_value) => diff_value(&child, old_value, new_value, out),
        }
    }
    for key in added_keys(old, new) {
        out.additive.push(format!("{path}/{key}: added"));
    }
}

/// Both sides of a comparison whose keyword takes an array, or a reshape
/// violation when either side is not an array.
fn both_arrays<'a>(
    path: &str,
    old: &'a Value,
    new: &'a Value,
    out: &mut Classification,
) -> Option<(&'a [Value], &'a [Value])> {
    match (old, new) {
        (Value::Array(old), Value::Array(new)) => Some((old, new)),
        _ => {
            out.violations
                .push(format!("{path}: expected an array on both sides (reshape)"));
            None
        }
    }
}

/// `required`: compared as string sets. Entries may be dropped (a field
/// gained `#[serde(default)]`), never added.
fn diff_required(path: &str, old: &Value, new: &Value, out: &mut Classification) {
    let Some((old, new)) = both_arrays(path, old, new, out) else {
        return;
    };
    for entry in new.iter().filter(|entry| !old.contains(entry)) {
        out.violations
            .push(format!("{path}: {entry} became required (reshape)"));
    }
    for entry in old.iter().filter(|entry| !new.contains(entry)) {
        out.additive
            .push(format!("{path}: {entry} no longer required"));
    }
}

/// `enum`: append-only, order-preserving — an inserted, removed, or
/// reordered value is a reshape (order is wire-meaningful under
/// index-based codecs).
fn diff_appended_values(path: &str, old: &Value, new: &Value, out: &mut Classification) {
    let Some((old, new)) = both_arrays(path, old, new, out) else {
        return;
    };
    if new.len() < old.len() {
        out.violations
            .push(format!("{path}: enum values removed (reshape)"));
        return;
    }
    for (index, (old_value, new_value)) in old.iter().zip(new).enumerate() {
        if old_value != new_value {
            out.violations.push(format!(
                "{path}/{index}: enum value changed or reordered, `{old_value}` -> `{new_value}` \
                 (reshape; new values append at the end)"
            ));
        }
    }
    for value in &new[old.len()..] {
        out.additive
            .push(format!("{path}: appended enum value {value}"));
    }
}

/// `anyOf` / `oneOf`: variants append at the end; surviving variants are
/// recursed into so an existing variant may itself evolve additively.
fn diff_appended_subschemas(path: &str, old: &Value, new: &Value, out: &mut Classification) {
    let Some((old, new)) = both_arrays(path, old, new, out) else {
        return;
    };
    if new.len() < old.len() {
        out.violations
            .push(format!("{path}: variants removed (reshape)"));
        return;
    }
    for (index, (old_value, new_value)) in old.iter().zip(new).enumerate() {
        diff_value(&format!("{path}/{index}"), old_value, new_value, out);
    }
    for _ in &new[old.len()..] {
        out.additive.push(format!("{path}: appended variant"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assert_additive(old: Value, new: Value) {
        let result = classify_schema_change(&old, &new);
        assert!(
            result.is_additive_only(),
            "expected additive, got violations: {:?}",
            result.violations
        );
    }

    fn assert_reshape(old: Value, new: Value) {
        let result = classify_schema_change(&old, &new);
        assert!(
            !result.is_additive_only(),
            "expected a reshape violation, got additive: {:?}",
            result.additive
        );
    }

    #[test]
    fn a_new_hub_method_is_additive_and_a_removed_one_a_reshape() {
        let old = json!({"terminal_hub": {"drain": {"request": {"type": "null"}}}});
        let new = json!({"terminal_hub": {
            "drain": {"request": {"type": "null"}},
            "hand_over": {"request": {"type": "null"}},
        }});
        assert_additive(old.clone(), new.clone());
        assert_reshape(new, old);
    }

    #[test]
    fn identical_schemas_are_additive() {
        let schema = json!({"x-session-protocol-version": 9, "$defs": {"A": {"type": "string"}}});
        assert_additive(schema.clone(), schema);
    }

    #[test]
    fn a_new_optional_property_is_additive() {
        assert_additive(
            json!({"$defs": {"S": {"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]}}}),
            json!({"$defs": {"S": {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": ["string", "null"], "default": null}}, "required": ["a"]}}}),
        );
    }

    #[test]
    fn a_new_required_property_is_a_reshape() {
        assert_reshape(
            json!({"$defs": {"S": {"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]}}}),
            json!({"$defs": {"S": {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "string"}}, "required": ["a", "b"]}}}),
        );
    }

    #[test]
    fn dropping_a_required_entry_is_additive() {
        assert_additive(
            json!({"$defs": {"S": {"required": ["a", "b"]}}}),
            json!({"$defs": {"S": {"required": ["a"]}}}),
        );
    }

    #[test]
    fn removing_a_property_is_a_reshape() {
        assert_reshape(
            json!({"$defs": {"S": {"properties": {"a": {"type": "string"}, "b": {"type": "string"}}}}}),
            json!({"$defs": {"S": {"properties": {"a": {"type": "string"}}}}}),
        );
    }

    #[test]
    fn an_appended_enum_value_is_additive_but_insertion_is_a_reshape() {
        let old = json!({"$defs": {"E": {"type": "string", "enum": ["a", "b"]}}});
        assert_additive(
            old.clone(),
            json!({"$defs": {"E": {"type": "string", "enum": ["a", "b", "c"]}}}),
        );
        assert_reshape(
            old.clone(),
            json!({"$defs": {"E": {"type": "string", "enum": ["a", "c", "b"]}}}),
        );
        assert_reshape(
            old,
            json!({"$defs": {"E": {"type": "string", "enum": ["a"]}}}),
        );
    }

    #[test]
    fn an_appended_variant_is_additive_and_a_removed_variant_is_a_reshape() {
        let old = json!({"$defs": {"E": {"anyOf": [{"type": "string"}, {"type": "object"}]}}});
        assert_additive(
            old.clone(),
            json!({"$defs": {"E": {"anyOf": [{"type": "string"}, {"type": "object"}, {"type": "integer"}]}}}),
        );
        assert_reshape(
            old,
            json!({"$defs": {"E": {"anyOf": [{"type": "string"}]}}}),
        );
    }

    #[test]
    fn an_existing_variant_may_itself_evolve_additively() {
        assert_additive(
            json!({"$defs": {"E": {"anyOf": [{"type": "object", "properties": {"a": {}}}]}}}),
            json!({"$defs": {"E": {"anyOf": [{"type": "object", "properties": {"a": {}, "b": {}}}]}}}),
        );
    }

    #[test]
    fn retyping_a_field_is_a_reshape() {
        assert_reshape(
            json!({"$defs": {"S": {"properties": {"a": {"type": "string"}}}}}),
            json!({"$defs": {"S": {"properties": {"a": {"type": "integer"}}}}}),
        );
    }

    #[test]
    fn a_new_definition_is_additive() {
        assert_additive(
            json!({"$defs": {"A": {"type": "string"}}}),
            json!({"$defs": {"A": {"type": "string"}, "B": {"type": "integer"}}}),
        );
    }

    #[test]
    fn a_removed_definition_is_a_reshape() {
        assert_reshape(
            json!({"$defs": {"A": {"type": "string"}, "B": {"type": "integer"}}}),
            json!({"$defs": {"A": {"type": "string"}}}),
        );
    }

    #[test]
    fn description_churn_is_additive() {
        assert_additive(
            json!({"$defs": {"S": {"description": "old words", "type": "string"}}}),
            json!({"$defs": {"S": {"description": "new words", "type": "string"}}}),
        );
    }

    #[test]
    fn the_version_marker_only_counts_when_numeric_on_both_sides_and_increasing() {
        // Some -> None: the marker vanishing is itself a reshape.
        assert_reshape(
            json!({"x-session-protocol-version": 10, "$defs": {}}),
            json!({"$defs": {}}),
        );
        // None -> Some: a marker appearing out of nowhere legitimizes
        // nothing.
        assert_reshape(
            json!({"$defs": {}}),
            json!({"x-session-protocol-version": 10, "$defs": {}}),
        );
        // Decrease: the marker only ever increases.
        assert_reshape(
            json!({"x-session-protocol-version": 10, "$defs": {"S": {"type": "string"}}}),
            json!({"x-session-protocol-version": 9, "$defs": {"S": {"type": "integer"}}}),
        );
        // Non-numeric marker on either side.
        assert_reshape(
            json!({"x-session-protocol-version": "10", "$defs": {}}),
            json!({"x-session-protocol-version": 11, "$defs": {}}),
        );
    }

    #[test]
    fn a_version_bump_marker_waves_a_reshape_through() {
        assert_additive(
            json!({"x-session-protocol-version": 9, "$defs": {"S": {"type": "string"}}}),
            json!({"x-session-protocol-version": 10, "$defs": {"S": {"type": "integer"}}}),
        );
        // ...but without the bump the same reshape fails.
        assert_reshape(
            json!({"x-session-protocol-version": 9, "$defs": {"S": {"type": "string"}}}),
            json!({"x-session-protocol-version": 9, "$defs": {"S": {"type": "integer"}}}),
        );
    }
}
