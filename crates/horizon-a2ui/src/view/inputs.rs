//! What a person puts in: each input shows what the data has at its
//! `value`'s path and writes there.

use horizon_components::{Field, Prompt, Range, Rows, Slider};

use horizon_ui::blitz_traits::events::DomEventData;
use keyboard_types::{Key as Pressed, NamedKey};

use super::*;
use crate::evaluate;
use crate::format::Moment;

impl Draw {
    /// The absolute path `component`'s value is kept at.
    fn kept_at(component: &Value, at: &At) -> String {
        let path = component["value"]["@path"].as_str().unwrap_or_default();
        pointer::resolved(path, &at.path)
    }

    /// `control` with its label over it, and under it what is wrong with
    /// what it holds, once a person has put something in.
    fn labeled(
        &self,
        component: &Value,
        at: &At,
        control: El,
        touched: Accessor<bool>,
        own: impl Fn(&Value) -> Option<String> + Send + Sync + 'static,
    ) -> El {
        let input = el("div").class(styles::INPUT);
        let input = match component.get("label") {
            Some(label) => input.child(el("div").class(styles::LABEL).text(self.text(label, at))),
            None => input,
        };
        let (component, at, data) = (component.clone(), at.clone(), self.data);
        let wrong = memo(move |_| {
            if !touched.get() {
                return Vec::new();
            }
            data.with(|data| {
                let scope = at.scope(data);
                let own = own(&scope.value(&component["value"]).unwrap_or_default());
                let failed = scope.failed_checks(&component).into_iter();
                (own.into_iter().map(|own| (true, own)))
                    .chain(failed.map(|failed| (failed.blocks, failed.message)))
                    .filter(|(_, message)| !message.is_empty())
                    .collect::<Vec<_>>()
            })
        });
        input.child(control).children(wrong.map_keyed(|wrong| {
            let (blocks, message) = wrong.get_untracked();
            Notice {
                tone: match blocks {
                    true => NoticeTone::Danger,
                    false => NoticeTone::Muted,
                },
                text: message.into(),
            }
            .view()
        }))
    }

    /// A field over the text at `path`.
    fn field(
        &self,
        path: String,
        value: Accessor<String>,
        prompt: Accessor<String>,
        is_long: bool,
        touched: impl Fn() + 'static,
    ) -> El {
        let input = match is_long {
            true => el("textarea"),
            false => el("input").attr("type", "text"),
        };
        let write = self.write;
        let field = Field {
            input,
            prompt: Some(Prompt {
                text: prompt,
                shown: Accessor::from(move || value.with(String::is_empty)),
            }),
            value: Some(value),
            on_input: Some(Callback::new(move |typed: String| {
                touched();
                write.run((path.clone(), Value::String(typed)));
            })),
            rows: is_long.then_some(Rows { min: 3, max: 12 }),
        };
        let typing = input.has_focus();
        el("div")
            .class(styles::BOX)
            // (Enter is the field's, where what is around the surface has a
            // use for it too.)
            .on("keydown", |event| {
                let DomEventData::KeyDown(key) = &event.data else {
                    return;
                };
                if key.key == Pressed::Named(NamedKey::Enter) {
                    horizon_ui::stop_propagation();
                }
            })
            .class(move || typing.get().then_some(styles::TYPING))
            .child(field)
    }

    pub(super) fn text_field(&self, component: &Value, at: &At) -> El {
        let (touched, set_touched) = signal(false);
        let prompt = match component.get("placeholder") {
            Some(placeholder) => self.text(placeholder, at),
            None => Accessor::value(String::new()),
        };
        let field = self.field(
            Self::kept_at(component, at),
            self.text(&component["value"], at),
            prompt,
            component["variant"] == "longText",
            move || set_touched.set(true),
        );
        let is_number = component["variant"] == "number";
        self.labeled(component, at, field, touched, move |value| {
            let is_wrong =
                is_number && !evaluate::text(value).is_empty() && evaluate::number(value).is_none();
            is_wrong.then(|| "This is to be a number.".to_string())
        })
    }

    pub(super) fn date_time(&self, component: &Value, at: &At) -> El {
        let (touched, set_touched) = signal(false);
        let form = match (
            component["enableDate"] == true,
            component["enableTime"] == true,
        ) {
            (true, true) => "YYYY-MM-DDTHH:MM",
            (false, true) => "HH:MM",
            _ => "YYYY-MM-DD",
        };
        let field = self.field(
            Self::kept_at(component, at),
            self.text(&component["value"], at),
            Accessor::value(form.to_string()),
            false,
            move || set_touched.set(true),
        );
        let bound = |name: &str| {
            let written = component.get(name);
            written.map_or(Accessor::value(String::new()), |written| {
                self.text(written, at)
            })
        };
        let (min, max) = (bound("min"), bound("max"));
        self.labeled(component, at, field, touched, move |value| {
            let written = evaluate::text(value);
            if written.is_empty() {
                return None;
            }
            // (As long as the form, or longer: with seconds, an offset.)
            let Some(moment) = Moment::read(&written).filter(|_| written.len() >= form.len())
            else {
                return Some(format!("This is to be written as {form}."));
            };
            let (min, max) = (min.get(), max.get());
            if Moment::read(&min).is_some_and(|min| moment < min) {
                return Some(format!("This is to be {min} or later."));
            }
            (Moment::read(&max).is_some_and(|max| moment > max))
                .then(|| format!("This is to be {max} or earlier."))
        })
    }

    pub(super) fn check_box(&self, component: &Value, at: &At) -> El {
        let (touched, set_touched) = signal(false);
        let value = self.value(&component["value"], at);
        let on = memo(move |_| value.with(evaluate::truth));
        let (path, write) = (Self::kept_at(component, at), self.write);
        let choice = el("div")
            .class(styles::CHOICE)
            .child(mark(on, false))
            .child(el("span").text(self.text(&component["label"], at)));
        let choice = pressable(choice, "switch", move || {
            set_touched.set(true);
            write.run((path.clone(), Value::Bool(!on.get_untracked())));
        });
        // (Its label is beside the box.)
        let mut unlabeled = component.clone();
        if let Some(unlabeled) = unlabeled.as_object_mut() {
            unlabeled.remove("label");
        }
        self.labeled(&unlabeled, at, choice, touched, |_| None)
    }

    pub(super) fn choice_picker(&self, component: &Value, at: &At) -> El {
        let (touched, set_touched) = signal(false);
        let value = self.value(&component["value"], at);
        let chosen = memo(move |_| {
            value.with(|value| match value {
                // (An agent may start a choice of one with its value alone.)
                Value::String(one) => vec![one.clone()],
                Value::Array(all) => all.iter().map(evaluate::text).collect(),
                _ => Vec::new(),
            })
        });
        let options: Vec<(String, Accessor<String>)> = (component["options"].as_array())
            .into_iter()
            .flatten()
            .map(|option| {
                let value = option["value"].as_str().unwrap_or_default();
                (value.to_string(), self.text(&option["label"], at))
            })
            .collect();
        let all: Vec<String> = options.iter().map(|(value, _)| value.clone()).collect();
        let several = component["variant"] == "multipleSelection";
        let (path, write) = (Self::kept_at(component, at), self.write);
        let choose = move |option: &str| {
            let was = chosen.get_untracked();
            let now: Vec<String> = match several {
                // (In the options' order, whatever the order of the presses.)
                true => (all.iter())
                    .filter(|one| was.contains(one) != (one.as_str() == option))
                    .cloned()
                    .collect(),
                false => vec![option.to_string()],
            };
            set_touched.set(true);
            write.run((path.clone(), Value::from(now)));
        };
        let chips = component["displayStyle"] == "chips";
        let (sought, set_sought) = signal(String::new());
        let list = el("div").class(match chips {
            true => styles::CHIPS,
            false => styles::LIST,
        });
        for (value, label) in options {
            let this = value.clone();
            let on = memo(move |_| chosen.with(|chosen| chosen.contains(&this)));
            let option = match chips {
                true => el("div")
                    .class(styles::CHIP)
                    .class(move || on.get().then_some(styles::ON))
                    .text(label),
                false => el("div")
                    .class(styles::CHOICE)
                    .child(mark(on, !several))
                    .child(el("span").text(label)),
            };
            let choose = choose.clone();
            let option = pressable(option, "choose", move || choose(&value));
            list.child(option.style("display", move || {
                let hidden = sought.with(|sought| {
                    !label.with(|label| label.to_lowercase().contains(&sought.to_lowercase()))
                });
                (if hidden { "none" } else { "flex" }).to_string()
            }));
        }
        let control = el("div").class(styles::INPUT);
        if component["filterable"] == true {
            control.child(el("div").class(styles::BOX).child(Field {
                input: el("input").attr("type", "text"),
                prompt: Some(Prompt {
                    text: "Filter".into(),
                    shown: Accessor::from(move || sought.with(String::is_empty)),
                }),
                value: None,
                on_input: Some(Callback::new(move |typed| set_sought.set(typed))),
                rows: None,
            }));
        }
        self.labeled(component, at, control.child(list), touched, |_| None)
    }

    pub(super) fn slider(&self, component: &Value, at: &At) -> El {
        let (touched, set_touched) = signal(false);
        let min = component["min"].as_f64().unwrap_or(0.0);
        let max = component["max"]
            .as_f64()
            .unwrap_or(100.0)
            .max(min + f64::EPSILON);
        let step = match component["steps"].as_f64() {
            Some(steps) if steps >= 1.0 => (max - min) / steps,
            // (Whole numbers where there are enough of them.)
            _ if max - min >= 10.0 => 1.0,
            _ => (max - min) / 100.0,
        };
        let written = self.value(&component["value"], at);
        let value = memo(move |_| written.with(evaluate::number).unwrap_or(min));
        let (path, write) = (Self::kept_at(component, at), self.write);
        let slider = Slider {
            value,
            range: Range { min, max, step },
            on_change: Callback::new(move |to: f64| {
                set_touched.set(true);
                // (Off a step by what a division leaves over.)
                let to = (to * 1e6).round() / 1e6;
                write.run((path.clone(), crate::template::number_value(to)));
            }),
        };
        let slides = el("div").class(styles::SLIDES).child(slider).child(
            el("span")
                .class(styles::LABEL)
                .text(move || crate::format::number(value.get(), None, false)),
        );
        self.labeled(component, at, slides, touched, |_| None)
    }
}

/// The box beside a choice, or its circle where only one can be made.
fn mark(on: Accessor<bool>, one: bool) -> El {
    el("span")
        .class((styles::MARK, one.then_some(styles::ONE)))
        .class(move || on.get().then_some(styles::ON))
        .when(
            move || on.get(),
            || icons::icon("check").unwrap_or_else(|| el("span")),
        )
}
