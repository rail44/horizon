//! Which row a list selects once the selected one is gone, and the keys
//! that move the selection.

use std::rc::Rc;

use horizon_ui::keys::Key;
use horizon_ui::{Accessor, memo};

/// The key selected among `now`, from the key `picked`, the key `selected`
/// in the run before and the keys there were then, narrowed by the search
/// `search` gives before and now: the picked key while it is among them;
/// else the one selected before while it is; else, where the search stayed
/// as it was, the key where the one selected before was (the last, if there
/// are fewer now); else the first; none where there are none. A search
/// that changed hides rows by narrowing, so the place of a row it hid is
/// not a place to keep: the first key found is selected.
pub fn selected_key<K: Clone + PartialEq>(
    picked: Option<&K>,
    selected: Option<&K>,
    before: &[K],
    now: &[K],
    search: (&str, &str),
) -> Option<K> {
    if let Some(picked) = picked
        && now.contains(picked)
    {
        return Some(picked.clone());
    }
    if let Some(selected) = selected
        && now.contains(selected)
    {
        return Some(selected.clone());
    }
    if search.0 == search.1
        && let Some(selected) = selected
    {
        let place = before.iter().position(|key| key == selected).unwrap_or(0);
        return now.get(place.min(now.len().saturating_sub(1))).cloned();
    }
    now.first().cloned()
}

/// [`selected_key`] as a memo for a list with no search, keeping the
/// selection and the keys of the run before.
pub fn remembered_selection<K>(
    keys: Accessor<Vec<K>>,
    picked: Accessor<Option<K>>,
) -> Accessor<Option<K>>
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    remembered(keys, picked, None)
}

/// [`selected_key`] as a memo for a list narrowed by `search`, keeping the
/// selection, the keys and the search of the run before.
pub fn remembered_selection_with_search<K>(
    keys: Accessor<Vec<K>>,
    picked: Accessor<Option<K>>,
    search: Accessor<String>,
) -> Accessor<Option<K>>
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    remembered(keys, picked, Some(search))
}

/// [`remembered_selection`], and [`remembered_selection_with_search`]: the
/// search, where there is one, read with the keys.
fn remembered<K>(
    keys: Accessor<Vec<K>>,
    picked: Accessor<Option<K>>,
    search: Option<Accessor<String>>,
) -> Accessor<Option<K>>
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    let choice = memo(move |before: Option<&(Option<K>, Vec<K>, String)>| {
        let now = keys.get();
        let searched = match search {
            Some(search) => search.get(),
            None => String::new(),
        };
        let picked = picked.get();
        let selected = selected_key(
            picked.as_ref(),
            before.and_then(|(selected, _, _)| selected.as_ref()),
            before.map_or(&[][..], |(_, before, _)| before.as_slice()),
            &now,
            (before.map_or("", |(_, _, was)| was.as_str()), &searched),
        );
        (selected, now, searched)
    });
    memo(move |_| choice.with(|(selected, _, _)| selected.clone()))
}

/// The keys that move a list's selection: j and down step on, k and up
/// back, doing `step` by one or the other.
pub fn move_keys(step: impl Fn(isize) + 'static) -> Key {
    let step: Rc<dyn Fn(isize)> = Rc::new(step);
    let bind = |by: isize| {
        let step = Rc::clone(&step);
        move || step(by)
    };
    Key::group("j/k", "move")
        .bind("j", bind(1))
        .bind("down", bind(1))
        .bind("k", bind(-1))
        .bind("up", bind(-1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_picked_among_the_keys_now_is_the_one_selected() {
        let now = ["a", "b", "c"];
        assert_eq!(
            selected_key(Some(&"c"), Some(&"a"), &["a", "b"], &now, ("", "x")),
            Some("c")
        );
    }

    #[test]
    fn the_key_selected_before_is_kept_while_it_is_among_the_keys_now() {
        let now = ["a", "b", "c"];
        assert_eq!(
            selected_key(Some(&"gone"), Some(&"b"), &["a", "b"], &now, ("", "x")),
            Some("b")
        );
    }

    #[test]
    fn the_key_at_the_place_of_the_one_selected_before_is_selected() {
        let now = ["a", "c", "d"];
        assert_eq!(
            selected_key(None, Some(&"b"), &["a", "b", "c"], &now, ("x", "x")),
            Some("c")
        );
        // Fewer now than the place: the last key.
        let now = ["a", "c"];
        assert_eq!(
            selected_key(None, Some(&"c"), &["a", "b", "c"], &now, ("", "")),
            Some("c")
        );
    }

    #[test]
    fn with_nothing_selected_before_the_first_key_is_selected() {
        let now = ["a", "b"];
        assert_eq!(selected_key(None, None, &[], &now, ("", "")), Some("a"));
        assert_eq!(selected_key::<&str>(None, None, &[], &[], ("", "")), None);
    }

    #[test]
    fn a_changed_search_selects_the_first_key_found() {
        let now = ["a", "c", "d"];
        assert_eq!(
            selected_key(None, Some(&"b"), &["a", "b", "c"], &now, ("", "x")),
            Some("a")
        );
    }

    #[test]
    fn a_gone_selected_key_keeps_its_place_when_the_keys_change_again() {
        let first = selected_key(
            Some(&"b"),
            Some(&"b"),
            &["a", "b", "c", "d"],
            &["a", "c", "d"],
            ("", ""),
        );
        assert_eq!(first, Some("c"));
        let second = selected_key(
            Some(&"b"),
            first.as_ref(),
            &["a", "c", "d"],
            &["a", "c", "d"],
            ("", ""),
        );
        assert_eq!(second, Some("c"));
    }
}
