//! `[layouts.<name>]`: trees the workspace can be put in, and
//! `startup_layout`, the one it is put in when Horizon starts
//! (`docs/workspace-layout-design.md`).
//!
//! A layout is kept as the file writes it and read into a [`Layout`] when
//! it is used: one that is not well formed is refused then, with what is
//! wrong with it, and leaves the rest of the file as it is.
//!
//! A node is a table with one of:
//!
//! - `view = "<name>"` and, if the view takes them, `arguments = [..]` --
//!   a view as `horizon new <name> <arguments>` makes it;
//! - `workspace = true` -- where the workspace as it is goes; at most one
//!   in a layout;
//! - `split = "horizontal" | "vertical"` and `children = [..]`, two or
//!   more, each of which may have a `weight` (1 where it has none);
//! - `tabs = [..]`, one or more, each a tab's tree.

use std::fmt;

/// A layout as it is read: a tree of views, splits and tab groups, with at
/// most one place for the workspace as it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    View {
        name: String,
        arguments: Vec<String>,
    },
    Workspace,
    Split {
        axis: LayoutAxis,
        /// Each child with its weight.
        children: Vec<(f32, Layout)>,
    },
    Tabs(Vec<Layout>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutAxis {
    Horizontal,
    Vertical,
}

/// What is wrong with a layout, and where in it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LayoutError(String);

impl fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for LayoutError {}

impl Layout {
    /// The layout `value` writes, as `[layouts.<name>]` holds it.
    pub fn read(value: &toml::Value) -> Result<Self, LayoutError> {
        let layout = node(value, "the layout", false)?;
        if layout.slots() > 1 {
            return Err(LayoutError(
                "a layout has one `workspace = true` at most".to_string(),
            ));
        }
        Ok(layout)
    }

    /// How many places for the workspace this tree has.
    fn slots(&self) -> usize {
        match self {
            Self::View { .. } => 0,
            Self::Workspace => 1,
            Self::Split { children, .. } => children.iter().map(|(_, child)| child.slots()).sum(),
            Self::Tabs(tabs) => tabs.iter().map(Self::slots).sum(),
        }
    }
}

/// The keys a node's table may have.
const NODE_KEYS: &[&str] = &[
    "view",
    "arguments",
    "workspace",
    "split",
    "children",
    "tabs",
    "weight",
];

/// What is wrong with the node at `at`: `what` says it.
fn wrong(at: &str, what: impl fmt::Display) -> LayoutError {
    LayoutError(format!("{at}: {what}"))
}

/// Which of the four kinds a node's table is.
#[derive(Clone, Copy)]
enum NodeKind {
    View,
    Workspace,
    Split,
    Tabs,
}

impl NodeKind {
    /// The kind `table` states, at `at` (what the error says it is);
    /// `weighed` where it is a split's child, which may have a weight.
    fn of(table: &toml::Table, at: &str, weighed: bool) -> Result<Self, LayoutError> {
        if let Some(key) = table.keys().find(|key| !NODE_KEYS.contains(&key.as_str())) {
            return Err(wrong(at, format!("no key `{key}`")));
        }
        if table.contains_key("weight") && !weighed {
            return Err(wrong(at, "`weight` is a split's child's only"));
        }
        let stated: Vec<Self> = [
            ("view", Self::View),
            ("workspace", Self::Workspace),
            ("split", Self::Split),
            ("tabs", Self::Tabs),
        ]
        .into_iter()
        .filter(|(key, _)| table.contains_key(*key))
        .map(|(_, kind)| kind)
        .collect();
        let [kind] = stated[..] else {
            return Err(wrong(
                at,
                "one of `view`, `workspace = true`, `split` or `tabs`",
            ));
        };
        if table.contains_key("arguments") && !matches!(kind, Self::View) {
            return Err(wrong(at, "`arguments` is a view's only"));
        }
        if table.contains_key("children") && !matches!(kind, Self::Split) {
            return Err(wrong(at, "`children` is a split's only"));
        }
        Ok(kind)
    }
}

/// The node `value` is, at `at` (what the error says it is); `weighed`
/// where it is a split's child, which may have a weight.
fn node(value: &toml::Value, at: &str, weighed: bool) -> Result<Layout, LayoutError> {
    let Some(table) = value.as_table() else {
        return Err(wrong(at, "a table"));
    };
    match NodeKind::of(table, at, weighed)? {
        NodeKind::View => read_view(table, at),
        NodeKind::Workspace => read_workspace(table, at),
        NodeKind::Split => read_split(table, at),
        NodeKind::Tabs => read_tabs(table, at),
    }
}

/// The view the table of a `view` node names, with its arguments.
fn read_view(table: &toml::Table, at: &str) -> Result<Layout, LayoutError> {
    let name = table["view"]
        .as_str()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| wrong(at, "`view` names a view"))?;
    let arguments = match table.get("arguments") {
        None => Vec::new(),
        Some(value) => value
            .as_array()
            .and_then(|values| {
                values
                    .iter()
                    .map(|value| value.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| wrong(at, "`arguments` is a list of strings"))?,
    };
    Ok(Layout::View {
        name: name.to_string(),
        arguments,
    })
}

/// The `workspace = true` node: where the workspace as it is goes.
fn read_workspace(table: &toml::Table, at: &str) -> Result<Layout, LayoutError> {
    match table["workspace"].as_bool() {
        Some(true) => Ok(Layout::Workspace),
        _ => Err(wrong(at, "`workspace = true`")),
    }
}

/// The split the table of a `split` node states: its axis and its weighed
/// children, two or more.
fn read_split(table: &toml::Table, at: &str) -> Result<Layout, LayoutError> {
    let axis = match table["split"].as_str() {
        Some("horizontal") => LayoutAxis::Horizontal,
        Some("vertical") => LayoutAxis::Vertical,
        _ => return Err(wrong(at, "`split` is \"horizontal\" or \"vertical\"")),
    };
    let children = table
        .get("children")
        .and_then(toml::Value::as_array)
        .filter(|children| children.len() >= 2)
        .ok_or_else(|| wrong(at, "a split has two `children` or more"))?;
    let children = children
        .iter()
        .enumerate()
        .map(|(index, child)| read_split_child(child, at, index + 1))
        .collect::<Result<Vec<_>, LayoutError>>()?;
    Ok(Layout::Split { axis, children })
}

/// One child of the split at `at`, `number` (from 1) saying which child it
/// is in an error: its weight (1 where it has none) and its own tree.
fn read_split_child(
    child: &toml::Value,
    at: &str,
    number: usize,
) -> Result<(f32, Layout), LayoutError> {
    let at = format!("{at}'s child {number}");
    let weight = match child.get("weight") {
        None => 1.0,
        Some(weight) => weight
            .as_float()
            .or_else(|| weight.as_integer().map(|weight| weight as f64))
            .map(|weight| weight as f32)
            .filter(|weight| weight.is_finite() && *weight > 0.0)
            .ok_or_else(|| wrong(&at, "`weight` is a number above 0"))?,
    };
    Ok((weight, node(child, &at, true)?))
}

/// The tab group the table of a `tabs` node states: one tab's tree or more.
fn read_tabs(table: &toml::Table, at: &str) -> Result<Layout, LayoutError> {
    let tabs = table["tabs"]
        .as_array()
        .filter(|tabs| !tabs.is_empty())
        .ok_or_else(|| wrong(at, "`tabs` is a list of one tab or more"))?;
    let tabs = tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| node(tab, &format!("{at}'s tab {}", index + 1), false))
        .collect::<Result<Vec<_>, LayoutError>>()?;
    Ok(Layout::Tabs(tabs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Layout, LayoutError> {
        let table: toml::Table = toml::from_str(text).expect("toml");
        Layout::read(&toml::Value::Table(table))
    }

    #[test]
    fn a_list_on_the_left_of_the_workspace_is_read() {
        let layout = read(
            r#"
            split = "horizontal"
            children = [
              { weight = 1, view = "sessions" },
              { weight = 3, workspace = true },
            ]
            "#,
        )
        .expect("a layout");
        assert_eq!(
            layout,
            Layout::Split {
                axis: LayoutAxis::Horizontal,
                children: vec![
                    (
                        1.0,
                        Layout::View {
                            name: "sessions".to_string(),
                            arguments: Vec::new(),
                        }
                    ),
                    (3.0, Layout::Workspace),
                ],
            }
        );
    }

    #[test]
    fn tabs_hold_trees_and_views_take_arguments() {
        let layout = read(
            r#"
            tabs = [
              { view = "wiki", arguments = ["index"] },
              { split = "vertical", children = [{ view = "board.list" }, { workspace = true }] },
            ]
            "#,
        )
        .expect("a layout");
        let Layout::Tabs(tabs) = layout else {
            panic!("tabs");
        };
        assert_eq!(
            tabs[0],
            Layout::View {
                name: "wiki".to_string(),
                arguments: vec!["index".to_string()],
            }
        );
        assert!(matches!(&tabs[1], Layout::Split { children, .. } if children[0].0 == 1.0));
    }

    #[test]
    fn what_is_not_well_formed_is_refused_with_where() {
        for (text, said) in [
            (r#"view = """#, "the layout: `view` names a view"),
            (r#"workspace = false"#, "the layout: `workspace = true`"),
            (
                r#"view = "a"
                split = "horizontal""#,
                "the layout: one of",
            ),
            (
                r#"split = "across"
                children = [{ view = "a" }, { view = "b" }]"#,
                "\"horizontal\" or \"vertical\"",
            ),
            (
                r#"split = "horizontal"
                children = [{ view = "a" }]"#,
                "two `children` or more",
            ),
            (
                r#"split = "horizontal"
                children = [{ view = "a" }, { view = "b", weight = 0 }]"#,
                "child 2: `weight`",
            ),
            (r#"tabs = []"#, "one tab or more"),
            (
                r#"view = "a"
                weight = 2"#,
                "a split's child's only",
            ),
            (
                r#"view = "a"
                colour = "red""#,
                "no key `colour`",
            ),
            (
                r#"split = "horizontal"
                children = [{ workspace = true }, { workspace = true }]"#,
                "one `workspace = true` at most",
            ),
        ] {
            let error = read(text).expect_err(text).to_string();
            assert!(error.contains(said), "{text}: {error}");
        }
    }

    #[test]
    fn the_file_names_its_layouts_and_the_one_at_startup() {
        let config = crate::parse(
            r#"
            startup_layout = "sidebar"

            [layouts.sidebar]
            split = "horizontal"
            children = [{ view = "sessions" }, { workspace = true }]

            [layouts.broken]
            view = 3
            "#,
        )
        .expect("a file with a broken layout is read");
        assert_eq!(config.startup_layout.as_deref(), Some("sidebar"));
        assert!(config.layout("sidebar").is_ok());
        let broken = config.layout("broken").expect_err("broken");
        assert!(broken.starts_with("the layout `broken`: "), "{broken}");
        assert_eq!(config.layout("none").expect_err("none"), "no layout `none`");
    }
}
