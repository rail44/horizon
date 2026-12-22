//! A surface drawn: its components as elements, following its data as the
//! agent and the person change it.
//!
//! What a press does, and what is outside the surface (a page, a file, an
//! image's bytes, a sheet over the workspace), is for whoever places it
//! ([`Does`]).

use std::rc::Rc;
use std::sync::Arc;

use horizon_components::markdown;
use horizon_components::{LINK, Notice, NoticeTone};
use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, el, memo, prevent_default, signal};
use serde_json::Value;

use crate::evaluate::Scope;
use crate::pointer;
use crate::validate::Components;

mod icons;
mod inputs;
mod shown;
mod styles;

/// A surface's components as they are written, at a version: written again,
/// they are another's, and drawn again.
#[derive(Clone)]
pub struct Written {
    pub version: u64,
    pub components: Arc<Components>,
}

impl PartialEq for Written {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
    }
}

impl horizon_ui::Keyed for Written {
    type Key = u64;

    fn key(&self) -> u64 {
        self.version
    }
}

/// A press of a button that sends something.
#[derive(Clone, Debug, PartialEq)]
pub struct Press {
    /// Which button it is on the surface, one of a list's items being its
    /// own.
    pub key: String,
    /// Its id among the components.
    pub component: String,
    /// What it says.
    pub label: String,
    /// The action's `event`.
    pub event: Value,
    /// Where relative paths of it are read, and in which item.
    pub path: String,
    pub index: Option<usize>,
}

/// What is made when it is wanted.
pub type Making = Rc<dyn Fn() -> El>;

/// What a surface asks of whoever places it.
#[derive(Clone, Copy)]
pub struct Does {
    pub press: Callback<Press>,
    pub open_url: Callback<String>,
    /// Opens the file at a path as the agent wrote it.
    pub open_file: Callback<String>,
    /// The image at a URL or a path, where it may be drawn.
    pub image: Callback<String, Option<El>>,
    /// Puts what is made over the workspace.
    pub over: Callback<Making>,
}

/// A surface.
pub struct Surface {
    pub written: Accessor<Written>,
    pub data: Accessor<Arc<Value>>,
    /// Told what a person put in, and where.
    pub write: Callback<(String, Value)>,
    /// The button pressed ([`Press::key`]) whose answer is waited for:
    /// none sends anything until it is over.
    pub sent: Accessor<Option<String>>,
    pub does: Does,
}

impl Component for Surface {
    fn view(self) -> El {
        let Surface {
            written,
            data,
            write,
            sent,
            does,
        } = self;
        let versions = Accessor::from(move || vec![written.get()]);
        el("div")
            .class(styles::SURFACE)
            .children(versions.map_keyed(move |written| {
                let draw = Draw {
                    components: written.with_untracked(|written| written.components.clone()),
                    data,
                    write,
                    sent,
                    does,
                };
                draw.component("root", &At::root())
            }))
    }
}

/// Where a component is: what relative paths are relative to, and in which
/// item of a list.
#[derive(Clone, Debug)]
struct At {
    path: String,
    index: Option<usize>,
}

impl At {
    fn root() -> Self {
        Self {
            path: "/".to_string(),
            index: None,
        }
    }

    fn scope<'a>(&'a self, data: &'a Value) -> Scope<'a> {
        Scope {
            data,
            path: &self.path,
            index: self.index,
        }
    }
}

/// What a surface's components are drawn with.
#[derive(Clone)]
struct Draw {
    components: Arc<Components>,
    data: Accessor<Arc<Value>>,
    write: Callback<(String, Value)>,
    sent: Accessor<Option<String>>,
    does: Does,
}

impl Draw {
    /// The component `id`, as it is at `at`; nothing for one not written.
    fn component(&self, id: &str, at: &At) -> El {
        self.component_or(id, at, None)
    }

    /// [`Draw::component`], a press of which does `instead` of what it says.
    fn component_or(&self, id: &str, at: &At, instead: Option<Callback<()>>) -> El {
        let Some(component) = self.components.get(id) else {
            return el("div");
        };
        let name = component["component"].as_str().unwrap_or_default();
        let drawn = match name {
            "Text" => self.words(component, at),
            "Image" => self.image(component, at),
            "Icon" => self.icon(component, at),
            "Video" | "AudioPlayer" => self.linked(component, at),
            "Row" => self.row(component, at),
            "Column" => self.column(component, at),
            "List" => self.list(component, at),
            "Card" => el("div")
                .class(styles::CARD)
                .child(self.component(component["child"].as_str().unwrap_or_default(), at)),
            "Tabs" => self.tabs(component, at),
            "Modal" => self.modal(component, at),
            "Divider" => el("div").class((
                styles::RULE,
                (component["axis"] == "vertical").then_some(styles::UPRIGHT),
            )),
            "Button" => self.button(id, component, at, instead),
            "TextField" => self.text_field(component, at),
            "CheckBox" => self.check_box(component, at),
            "ChoicePicker" => self.choice_picker(component, at),
            "Slider" => self.slider(component, at),
            "DateTimeInput" => self.date_time(component, at),
            "Table" => self.table(component, at),
            "Code" => self.code(component, at),
            "Diff" => self.diff(component, at),
            "FileLink" => self.file_link(component, at),
            _ => el("div"),
        };
        match component["weight"].as_f64() {
            Some(weight) => drawn.style("flex", format!("{weight} 1 0")),
            None => drawn,
        }
    }

    /// What `written` comes to at `at`, following the data.
    fn value(&self, written: &Value, at: &At) -> Accessor<Value> {
        let (written, at, data) = (written.clone(), at.clone(), self.data);
        memo(move |_| data.with(|data| at.scope(data).value(&written).unwrap_or_default()))
    }

    fn text(&self, written: &Value, at: &At) -> Accessor<String> {
        if let Value::String(text) = written {
            return Accessor::value(text.clone());
        }
        let (written, at, data) = (written.clone(), at.clone(), self.data);
        memo(move |_| data.with(|data| at.scope(data).text(&written)))
    }

    /// What `written` comes to now.
    fn text_now(&self, written: &Value, at: &At) -> String {
        (self.data).with_untracked(|data| at.scope(data).text(written))
    }

    /// Puts the components `component` holds in `into`: those it names, or
    /// one for each item of a list.
    fn held(&self, into: El, component: &Value, at: &At) -> El {
        let children = &component["children"];
        if let Value::Array(ids) = children {
            return into.children((ids.iter()).map(|id| {
                let id = id.as_str().unwrap_or_default();
                self.component(id, at)
            }));
        }
        let id = children["componentId"].as_str().unwrap_or_default();
        let path = pointer::resolved(children["path"].as_str().unwrap_or_default(), &at.path);
        let (draw, id) = (self.clone(), id.to_string());
        let each = self.items(&path).map_keyed(move |index| {
            let index = index.get_untracked();
            let at = At {
                path: format!("{path}/{index}"),
                index: Some(index),
            };
            draw.component(&id, &at)
        });
        into.children(each)
    }

    /// The places of the items of the list the data has at `path`.
    fn items(&self, path: &str) -> Accessor<Vec<usize>> {
        let (path, data) = (path.to_string(), self.data);
        let count = memo(move |_| {
            data.with(|data| {
                (pointer::get(data, &path).and_then(Value::as_array)).map_or(0, Vec::len)
            })
        });
        Accessor::from(move || (0..count.get()).collect())
    }

    /// Whether what `component` holds stands in a line, none of it a block
    /// of its own.
    fn is_in_line(&self, component: &Value) -> bool {
        const BLOCKS: &[&str] = &[
            "Card", "Column", "List", "Table", "Code", "Diff", "Tabs", "Row",
        ];
        crate::validate::held(component).iter().all(|(id, _, _)| {
            let held = self.components.get(id);
            let name = held.and_then(|held| held["component"].as_str());
            !name.is_some_and(|name| BLOCKS.contains(&name))
        })
    }

    fn row(&self, component: &Value, at: &At) -> El {
        let in_line = self.is_in_line(component);
        // (Text gives way to what is beside it; what does not goes on to
        // the next line.)
        let has_text = crate::validate::held(component).iter().any(|(id, _, _)| {
            (self.components.get(id)).is_some_and(|held| held["component"] == "Text")
        });
        let row = el("div").class((styles::ROW, (in_line && !has_text).then_some(styles::WRAPS)));
        let row = placed(row, component);
        // (What stands in a line is in the middle of it, where nothing
        // says.)
        let row = match component.get("align") {
            None if in_line => row.style("align-items", "center"),
            _ => row,
        };
        self.held(row, component, at)
    }

    fn column(&self, component: &Value, at: &At) -> El {
        self.held(
            placed(el("div").class(styles::COLUMN), component),
            component,
            at,
        )
    }

    fn list(&self, component: &Value, at: &At) -> El {
        let across = (component["direction"] == "horizontal").then_some(styles::ACROSS);
        let list = placed(el("div").class((styles::LIST, across)), component);
        self.held(list, component, at)
    }

    fn tabs(&self, component: &Value, at: &At) -> El {
        let tabs = component["tabs"].as_array().cloned().unwrap_or_default();
        let (chosen, set_chosen) = signal(0usize);
        let titles = el("div").class(styles::TITLES);
        let titles = titles.children(tabs.iter().enumerate().map(|(index, tab)| {
            pressable(
                el("div")
                    .class(styles::TITLE)
                    .class(move || (chosen.get() == index).then_some(styles::CHOSEN))
                    .text(self.text(&tab["title"], at)),
                "show",
                move || set_chosen.set(index),
            )
        }));
        let (draw, at) = (self.clone(), at.clone());
        let shown = Accessor::from(move || vec![chosen.get()]).map_keyed(move |index| {
            let child = tabs.get(index.get_untracked()).map(|tab| &tab["child"]);
            let child = child.and_then(Value::as_str).unwrap_or_default();
            draw.component(child, &at)
        });
        let body = el("div").class(styles::SURFACE).children(shown);
        el("div").class(styles::TABS).child(titles).child(body)
    }

    fn modal(&self, component: &Value, at: &At) -> El {
        let content = component["content"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let trigger = component["trigger"].as_str().unwrap_or_default();
        let (draw, there) = (self.clone(), at.clone());
        let open = Callback::new(move |()| {
            let (draw, there, content) = (draw.clone(), there.clone(), content.clone());
            let over = draw.does.over;
            over.run(Rc::new(move || draw.component(&content, &there)));
        });
        // (A button here opens the content, and nothing is sent of it.)
        let is_button =
            (self.components.get(trigger)).is_some_and(|held| held["component"] == "Button");
        match is_button {
            true => self.component_or(trigger, at, Some(open)),
            false => pressable(self.component(trigger, at), "open", move || open.run(())),
        }
    }
}

/// `element` with how `component` says what it holds is placed.
fn placed(element: El, component: &Value) -> El {
    let side = |side: &str| match side {
        "start" => "flex-start",
        "end" => "flex-end",
        "spaceBetween" => "space-between",
        "spaceAround" => "space-around",
        "spaceEvenly" => "space-evenly",
        "center" => "center",
        _ => "stretch",
    };
    let mut element = element;
    if let Some(justify) = component["justify"].as_str() {
        element = element.style("justify-content", side(justify));
    }
    if let Some(align) = component["align"].as_str() {
        element = element.style("align-items", side(align));
    }
    element
}

/// `element`, reached by the keys, doing `does` for a click, Enter or
/// Space.
fn pressable(element: El, said: &'static str, does: impl Fn() + Clone + 'static) -> El {
    let (by_enter, by_space) = (does.clone(), does.clone());
    element
        .attr("tabindex", "0")
        .on("click", move |_| {
            horizon_ui::stop_propagation();
            // (A press, and a click, leave the keys where they were.)
            prevent_default();
            does();
        })
        .on("pointerdown", |_| prevent_default())
        .keys(vec![
            Key::group("enter", said)
                .bind("enter", by_enter)
                .bind("space", by_space)
                .hidden(),
        ])
}
