//! Every component in every kind it has, on one page: what the components
//! are looked at on (the `components` preview, `tests/components.rs`'s
//! picture).

use horizon_ui::{Accessor, Callback, Component, El, el};

use super::{
    AlertDialog, Badge, BadgedIcon, Button, ButtonKind, ButtonSize, CARD, CARD_SENT, Chip, Field,
    Icon, LINK, LIST_ROW, MenuButton, MenuItem, MenuLabel, Notice, NoticeTone, Prompt,
    ROW_SELECTED, Switch, Tone,
};

mod styles {
    horizon_ui::css_module! {"
        .gallery { display: flex; flex-direction: column; gap: var(--u24); height: 100%;
                   box-sizing: border-box; padding: var(--u24); overflow-y: scroll;
                   background: var(--background); color: var(--text);
                   font-family: var(--font-family); font-size: var(--body-size);
                   line-height: var(--body-line); }
        .entry { display: flex; flex-direction: column; gap: var(--u8); }
        .name { font-weight: 600; }
        .line { display: flex; align-items: flex-start; gap: var(--u8); }
        .said { font-size: var(--meta-size); line-height: var(--meta-line);
                color: var(--text-muted); }
        .sample-row { padding: var(--u4) var(--u8); cursor: pointer; }
        .sample-card { width: calc(var(--u32) * 10); }
        .holds-open { width: calc(var(--u32) * 7); height: calc(var(--u32) * 4);
                      display: flex; justify-content: flex-end; }
    "}
}

/// A switch that starts `on`, and turns as it is pressed.
fn switch(on: bool) -> El {
    let (on, set_on) = horizon_ui::signal(on);
    Switch {
        label: "sample".into(),
        on,
        on_change: Callback::new(move |to| set_on.set(to)),
    }
    .view()
}

/// One component in the gallery: its name, and lines of it as it is
/// placed, each with what the line is.
fn entry(name: &str, lines: Vec<(&str, Vec<El>)>) -> El {
    el("div")
        .class(styles::ENTRY)
        .child(el("div").class(styles::NAME).text(name))
        .children(lines.into_iter().map(|(said, shown)| {
            el("div")
                .class(styles::LINE)
                .children(shown)
                .child(el("span").class(styles::SAID).text(said))
        }))
}

fn buttons() -> El {
    use ButtonKind::Primary;
    use ButtonSize::Small;
    entry(
        "button",
        vec![
            (
                "the one thing to do next, and the others beside it",
                vec![
                    Button {
                        label: "Reply".into(),
                        kind: Primary,
                        ..Default::default()
                    }
                    .view(),
                    Button {
                        label: "Close".into(),
                        ..Default::default()
                    }
                    .view(),
                    Button {
                        label: "Session".into(),
                        ..Default::default()
                    }
                    .view(),
                ],
            ),
            (
                "with the key that does the same",
                vec![
                    Button {
                        label: "Keep".into(),
                        key: Some("Esc".into()),
                        ..Default::default()
                    }
                    .view(),
                    Button {
                        label: "Terminate".into(),
                        key: Some("y".into()),
                        kind: ButtonKind::Danger,
                        ..Default::default()
                    }
                    .view(),
                ],
            ),
            (
                "small, in a line of text",
                vec![
                    Button {
                        label: "Stop".into(),
                        size: Small,
                        ..Default::default()
                    }
                    .view(),
                    Button {
                        label: "Approve".into(),
                        kind: Primary,
                        size: Small,
                        ..Default::default()
                    }
                    .view(),
                ],
            ),
            (
                "with a picture in place of the words",
                vec![
                    Button {
                        label: "New Tab".into(),
                        icon: Some(Icon::Plus),
                        ..Default::default()
                    }
                    .view(),
                ],
            ),
        ],
    )
}

/// A menu button, shut and open: what it does to the row it is on, each
/// with its key.
fn menus() -> El {
    let menu = |open: bool| {
        MenuButton {
            label: MenuLabel::More,
            items: (vec![
                MenuItem {
                    label: "Go to".to_string(),
                    key: Some("Enter".to_string()),
                    ..Default::default()
                },
                MenuItem {
                    label: "Open a terminal there".to_string(),
                    key: Some("t".to_string()),
                    ..Default::default()
                },
                MenuItem {
                    label: "Terminate".to_string(),
                    key: Some("x".to_string()),
                    danger: true,
                },
            ])
            .into(),
            opens_on: None,
            on_open: None,
            starts_open: open,
            on_select: Callback::new(|_| {}),
            within: None,
        }
        .view()
    };
    entry(
        "menu button",
        vec![
            ("shut", vec![menu(false)]),
            (
                "open",
                vec![el("div").class(styles::HOLDS_OPEN).child(menu(true))],
            ),
        ],
    )
}

/// An alert dialog, as it asks before a session is ended.
fn alerts() -> El {
    entry(
        "alert dialog",
        vec![(
            "before what cannot be taken back; the keys on the button that keeps things",
            vec![
                AlertDialog {
                    title: "Terminate “build”?".into(),
                    description: "It ends what runs in it.".into(),
                    action: "Terminate".into(),
                    action_key: Some("y".to_string()),
                    cancel: "Keep".into(),
                    danger: true,
                    on_action: Callback::new(|_| {}),
                    on_cancel: Callback::new(|_| {}),
                }
                .view(),
            ],
        )],
    )
}

/// A field's box, empty with its prompt and with something typed.
fn fields() -> El {
    let boxed = |field: El| {
        el("div")
            .attr(
                "style",
                "flex: none; width: 240px; padding: var(--u4) var(--u8); \
                 border: var(--line) solid var(--border); border-radius: var(--radius);",
            )
            .child(field)
    };
    let typed = el("input").attr("type", "text");
    typed.set_value("something typed");
    entry(
        "field",
        vec![(
            "empty with its prompt, and typed in (the box around is whoever places it's)",
            vec![
                boxed(
                    Field {
                        input: el("input").attr("type", "text"),
                        prompt: Some(Prompt {
                            text: "Add a task...".into(),
                            shown: true.into(),
                        }),
                        value: None,
                        on_input: None,
                        rows: None,
                    }
                    .view(),
                ),
                boxed(
                    Field {
                        input: typed,
                        prompt: None,
                        value: None,
                        on_input: None,
                        rows: None,
                    }
                    .view(),
                ),
            ],
        )],
    )
}

/// Rendered Markdown, with each way its headings are drawn.
fn markdown() -> El {
    use crate::markdown::{Headings, render};

    const SAMPLE: &str = "# A heading\n\nA paragraph with `code` in it, a [link](there), and \
        **bold**.\n\n## A second heading\n\n- one item\n- another\n\n```rust\nfn main() \
        {}\n```\n\n> Something quoted.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
    let shown = |headings| {
        el("div")
            .attr("style", "flex: 1; min-width: 0;")
            .child(render(SAMPLE, headings, None))
    };
    entry(
        "markdown",
        vec![(
            "a page or a message, and a post among posts",
            vec![shown(Headings::Scaled), shown(Headings::AsText)],
        )],
    )
}

/// The gallery.
pub fn gallery() -> El {
    let tones = [
        (Tone::Muted, "muted"),
        (Tone::Accent, "accent"),
        (Tone::Success, "success"),
        (Tone::Info, "info"),
        (Tone::Warning, "warning"),
        (Tone::Danger, "danger"),
    ];
    let gallery = el("div")
        .class(styles::GALLERY)
        .child(entry(
            "switch",
            vec![("on, and off", vec![switch(true), switch(false)])],
        ))
        .child(entry(
            "chip",
            vec![
                (
                    "every tone",
                    tones.iter().map(|(tone, name)| chip(*tone, name)).collect(),
                ),
                (
                    "as views say things",
                    vec![
                        chip(Tone::Accent, "doing"),
                        chip(Tone::Info, "review"),
                        chip(Tone::Accent, "3 unread"),
                        chip(Tone::Danger, "Failed"),
                        chip(Tone::Muted, "Stopped"),
                        chip(Tone::Muted, "Enter"),
                    ],
                ),
            ],
        ))
        .child(entry(
            "icon",
            vec![
                (
                    "Phosphor's, regular, in the color of the text around it",
                    vec![Icon::DotsThree.view(), Icon::DotsSixVertical.view()],
                ),
                (
                    "a size up, with a badge on its corner",
                    [
                        None,
                        Some((Tone::Info, true)),
                        Some((Tone::Warning, false)),
                        Some((Tone::Danger, false)),
                        Some((Tone::Accent, false)),
                    ]
                    .into_iter()
                    .map(|badge| {
                        BadgedIcon {
                            icon: Icon::TerminalWindow.view(),
                            badge: Accessor::value(
                                badge.map(|(tone, turning)| Badge { tone, turning }),
                            ),
                        }
                        .view()
                    })
                    .collect(),
                ),
            ],
        ))
        .child(buttons())
        .child(entry(
            "card",
            vec![
                (
                    "a turn, a post",
                    vec![
                        el("div")
                            .class((CARD, styles::SAMPLE_CARD))
                            .text("The frames are built in the session loop."),
                    ],
                ),
                (
                    "one the owner sent",
                    vec![
                        el("div")
                            .class((CARD, CARD_SENT, styles::SAMPLE_CARD))
                            .text("Paint again only the rows that changed."),
                    ],
                ),
            ],
        ))
        .child(menus())
        .child(alerts())
        .child(fields())
        .child(entry(
            "notice",
            vec![
                ("muted", vec![notice(NoticeTone::Muted, "Session ended")]),
                (
                    "warning",
                    vec![notice(NoticeTone::Warning, "Context is nearly full")],
                ),
                (
                    "danger",
                    vec![notice(NoticeTone::Danger, "Session is unreachable")],
                ),
            ],
        ))
        .child(entry(
            "link",
            vec![(
                "underlined on hover",
                vec![el("span").class(LINK).text("Read more")],
            )],
        ));
    gallery
        .child(entry(
            "list row",
            vec![(
                "plain and selected; hover either row",
                vec![
                    el("div")
                        .child(
                            el("div")
                                .class(LIST_ROW)
                                .class(styles::SAMPLE_ROW)
                                .text("README.md"),
                        )
                        .child(
                            el("div")
                                .class(LIST_ROW)
                                .class((styles::SAMPLE_ROW, ROW_SELECTED))
                                .text("Cargo.toml"),
                        ),
                ],
            )],
        ))
        .child(markdown());
    gallery
}

/// A notice saying `text` in `tone`.
fn notice(tone: NoticeTone, text: &str) -> El {
    Notice {
        tone,
        text: text.into(),
    }
    .view()
}

/// A chip saying `text` in `tone`.
fn chip(tone: Tone, text: &str) -> El {
    Chip {
        tone: tone.into(),
        text: text.into(),
    }
    .view()
}
