//! What a surface shows and what it sends: text, pictures, links, tables,
//! code, and buttons.

use super::*;

impl Draw {
    pub(super) fn words(&self, component: &Value, at: &At) -> El {
        let text = self.text(&component["text"], at);
        if component["variant"] == "caption" {
            return el("div").class(styles::CAPTION).text(text);
        }
        let open_url = self.does.open_url;
        let drawn = Accessor::from(move || vec![text.get()]).map_keyed(move |text| {
            markdown::render(
                &text.get_untracked(),
                markdown::Headings::Scaled,
                Some(open_url),
            )
        });
        el("div").class(styles::TEXT).children(drawn)
    }

    /// What is on the web is not fetched: that it was is told to whoever
    /// has it, and the address may be made to say what the agent has read.
    pub(super) fn image(&self, component: &Value, at: &At) -> El {
        let url = self.text(&component["url"], at);
        let description = component.get("description");
        let description = description.map(|said| self.text(said, at));
        let height = match component["variant"].as_str() {
            Some("icon") => Some("var(--u24)"),
            Some("avatar") => Some("calc(var(--u32) * 1.5)"),
            Some("smallFeature") => Some("calc(var(--u32) * 3)"),
            Some("mediumFeature") => Some("calc(var(--u32) * 6)"),
            _ => None,
        };
        let fit = match component["fit"].as_str() {
            Some("scaleDown") => "scale-down",
            Some("cover") => "cover",
            Some("none") => "none",
            Some("fill") => "fill",
            // (Drawn out of its shape only where that is asked for.)
            _ => "contain",
        };
        let does = self.does;
        let drawn = Accessor::from(move || vec![url.get()]).map_keyed(move |url| {
            let url = url.get_untracked();
            match does.image.run(url.clone()) {
                Some(image) => {
                    let image = el("div")
                        .class((styles::IMAGE, height.map(|_| styles::FIXED)))
                        .child(image.style("object-fit", fit));
                    match height {
                        Some(height) => image.style("height", height),
                        None => image,
                    }
                }
                None => link(
                    description.unwrap_or(Accessor::value(named(&url))),
                    move || does.open_url.run(url.clone()),
                ),
            }
        });
        el("div").children(drawn)
    }

    pub(super) fn icon(&self, component: &Value, at: &At) -> El {
        let name = self.text(&component["name"], at);
        let drawn = Accessor::from(move || vec![name.get()])
            .map_keyed(|name| icons::icon(&name.get_untracked()).unwrap_or_else(|| el("span")));
        el("span").class(styles::ICON).children(drawn)
    }

    /// What is played elsewhere: a link to it.
    pub(super) fn linked(&self, component: &Value, at: &At) -> El {
        let url = self.text(&component["url"], at);
        let said = match component.get("description") {
            Some(description) => self.text(description, at),
            None => url,
        };
        let open_url = self.does.open_url;
        el("div").child(link(said, move || open_url.run(url.get_untracked())))
    }

    pub(super) fn file_link(&self, component: &Value, at: &At) -> El {
        let path = self.text(&component["path"], at);
        let said = match component.get("label") {
            Some(label) => self.text(label, at),
            None => path,
        };
        let open_file = self.does.open_file;
        el("div").child(link(said, move || open_file.run(path.get_untracked())))
    }

    pub(super) fn code(&self, component: &Value, at: &At) -> El {
        el("div")
            .class(styles::CODE)
            .text(self.text(&component["code"], at))
    }

    pub(super) fn diff(&self, component: &Value, at: &At) -> El {
        let patch = self.text(&component["patch"], at);
        let lines = Accessor::from(move || vec![patch.get()]).map_keyed(|patch| {
            let patch = patch.get_untracked();
            el("div").children(patch.lines().map(|line| {
                let about = ["+++", "---", "@@", "diff ", "index ", "\\ "];
                let kind = match line {
                    line if about.iter().any(|about| line.starts_with(about)) => {
                        Some(styles::ABOUT)
                    }
                    line if line.starts_with('+') => Some(styles::ADDED),
                    line if line.starts_with('-') => Some(styles::REMOVED),
                    _ => None,
                };
                el("div").class((styles::LINE, kind)).text(line)
            }))
        });
        el("div").class(styles::DIFF).children(lines)
    }

    pub(super) fn table(&self, component: &Value, at: &At) -> El {
        let columns = component["columns"].as_array().cloned().unwrap_or_default();
        let side = |column: &Value| (column["align"] == "end").then_some(styles::END);
        let head = el("tr").children((columns.iter()).map(|column| {
            el("th")
                .class(side(column))
                .text(self.text(&column["label"], at))
        }));
        let rows = component["rows"]["@path"].as_str().unwrap_or_default();
        let path = pointer::resolved(rows, &at.path);
        let draw = self.clone();
        let rows = self.items(&path).map_keyed(move |index| {
            let index = index.get_untracked();
            let at = At {
                path: format!("{path}/{index}"),
                index: Some(index),
            };
            el("tr").children((columns.iter()).map(|column| {
                el("td")
                    .class(side(column))
                    .text(draw.text(&column["value"], &at))
            }))
        });
        el("div").class(styles::TABLE).child(
            el("table")
                .child(el("thead").child(head))
                .child(el("tbody").children(rows)),
        )
    }

    /// What `id`, a button's child, says: its words, or its picture's name.
    fn label(&self, id: &str, at: &At) -> String {
        let Some(component) = self.components.get(id) else {
            return String::new();
        };
        let own = component.get("text").or(component.get("name"));
        match own {
            Some(own) => self.text_now(own, at),
            None => (crate::validate::held(component).iter())
                .map(|(id, _, _)| self.label(id, at))
                .find(|label| !label.is_empty())
                .unwrap_or_default(),
        }
    }

    pub(super) fn button(
        &self,
        id: &str,
        component: &Value,
        at: &At,
        instead: Option<Callback<()>>,
    ) -> El {
        let child = component["child"].as_str().unwrap_or_default();
        let key = match at.index {
            Some(_) => format!("{id} {}", at.path),
            None => id.to_string(),
        };
        let (checked, data, there) = (component.clone(), self.data, at.clone());
        let failed = memo(move |_| {
            data.with(|data| {
                (there.scope(data).failed_checks(&checked).into_iter())
                    .find(|failed| failed.blocks)
                    .map(|failed| failed.message)
            })
        });
        let event = component["action"].get("event").cloned();
        let sends = event.is_some() && instead.is_none();
        let sent = self.sent;
        let is_off = move || failed.get().is_some() || (sends && sent.get().is_some());
        let variant = match component["variant"].as_str() {
            Some("primary") => Some(styles::PRIMARY),
            Some("borderless") => Some(styles::BORDERLESS),
            _ => None,
        };
        let (draw, there, child_id) = (self.clone(), at.clone(), child.to_string());
        let (component_id, call) = (id.to_string(), component["action"]["functionCall"].clone());
        let this = key.clone();
        let press = move || {
            let off = horizon_ui::untrack(is_off);
            if off {
                return;
            }
            if let Some(instead) = instead {
                instead.run(());
            } else if let Some(event) = &event {
                draw.does.press.run(Press {
                    key: key.clone(),
                    component: component_id.clone(),
                    label: draw.label(&child_id, &there),
                    event: event.clone(),
                    path: there.path.clone(),
                    index: there.index,
                });
            } else {
                let url = (draw.data)
                    .with_untracked(|data| crate::evaluate::url_opened(&call, &there.scope(data)));
                if let Ok(url) = url {
                    draw.does.open_url.run(url);
                }
            }
        };
        // (Its label is its words as they are: a button's text is no
        // Markdown.)
        let label = match self.components.get(child) {
            Some(text) if text["component"] == "Text" => {
                el("span").text(self.text(&text["text"], at))
            }
            _ => self.component(child, at),
        };
        let button = el("div")
            .class((styles::PRESS, variant))
            .class(move || is_off().then_some(styles::OFF))
            .child(label)
            .when(
                move || sent.with(|sent| sent.as_deref() == Some(this.as_str())),
                || el("span").text("· sent"),
            );
        el("div")
            .class(styles::PRESSED)
            .child(pressable(button, "press", press))
            .children(
                Accessor::from(move || {
                    (failed.get().into_iter())
                        .filter(|message| !message.is_empty())
                        .collect::<Vec<_>>()
                })
                .map_keyed(|message| {
                    Notice {
                        tone: NoticeTone::Muted,
                        text: message,
                    }
                    .view()
                }),
            )
    }
}

/// What an image nothing describes is called: where it is, without the
/// rest of its address.
fn named(url: &str) -> String {
    let host = (url.split_once("://")).and_then(|(_, rest)| rest.split(['/', '?', '#']).next());
    match host {
        Some(host) if !host.is_empty() => format!("Image at {host}"),
        _ => "Image".to_string(),
    }
}

fn link(said: Accessor<String>, open: impl Fn() + Clone + 'static) -> El {
    pressable(
        el("span").class((LINK, styles::LINKED)).text(said),
        "open",
        open,
    )
}
