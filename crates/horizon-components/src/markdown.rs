//! Markdown as elements of the document, drawn the same wherever it is
//! placed: an agent's message, a post, a Markdown file.

use horizon_ui::{Callback, El, el};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

mod styles {
    horizon_ui::css_module! {"
        .body {
            > :first-child { margin-top: 0; }
            > :last-child { margin-bottom: 0; }
            /* Each level a step smaller, and more room above a heading
               than under it: it opens what is under it. */
            h1, h2, h3 { font-weight: 600; }
            h1 { font-size: var(--t1-size); line-height: var(--t1-line);
                 margin: var(--u24) 0 var(--u8) 0; }
            h2 { font-size: var(--t2-size); line-height: var(--t2-line);
                 margin: var(--u16) 0 var(--u8) 0; }
            h3 { font-size: var(--body-size); line-height: var(--body-line);
                 margin: var(--u16) 0 var(--u4) 0; }
            p, ul, ol, pre, blockquote, table { margin: 0 0 var(--u8) 0; }
            ul, ol { padding-left: calc(var(--u4) * 5); }
            li { margin-bottom: var(--u4); }
            /* A list in an item ends where its last item does: the next
               item is as far from it as from any other. */
            li > ul, li > ol { margin-bottom: 0; }
            pre { padding: var(--u16); border: var(--line) solid var(--border);
                  border-radius: var(--radius-large); line-height: 1.5;
                  background: var(--band); overflow-x: scroll; }
            code { font-family: var(--font-family); }
            /* (A block's code is on the block's ground.) */
            pre code { background: transparent; }
            :not(pre) > code { padding: 0 var(--u4); border-radius: var(--radius-small);
                               font-size: var(--meta-size); background: var(--band); }
            blockquote { padding-left: var(--u12);
                         border-left: var(--line-strong) solid var(--border);
                         color: var(--text-muted); }
            /* One line between cells, and a rounded edge round the table:
               the cells meet, the table draws the edge, and each cell the
               line on its right and under it, but the last column's and
               the last row's. */
            table { border-spacing: 0; border: var(--line) solid var(--border);
                    border-radius: var(--radius); }
            td, th { padding: var(--u2) var(--u8);
                     border-right: var(--line) solid var(--border);
                     border-bottom: var(--line) solid var(--border); }
            tr > :last-child { border-right: none; }
            tr:last-child > * { border-bottom: none; }
            th { font-weight: 600; }
            hr { border: none; border-top: var(--line) solid var(--border);
                 margin: var(--u12) 0; }
            /* A task's box is where the item's bullet would be: it hangs
               into the list's padding, so the text is where the other
               items' is. */
            .task-item { list-style-type: none; }
            .task { display: inline-block; box-sizing: border-box;
                    width: var(--u12); height: var(--u12);
                    margin: 0 var(--u8) 0 calc(var(--u4) * -5 + var(--u2));
                    border: var(--line) solid var(--border); border-radius: var(--radius-small);
                    vertical-align: middle; text-align: center;
                    font-size: var(--micro-size); line-height: var(--u12); }
            .task.done { background: var(--accent); border-color: var(--accent);
                         color: var(--on-accent); }
            .task-item.done { color: var(--text-muted); }
        }
        .body.plain-headings h1, .body.plain-headings h2 {
            font-size: var(--body-size); line-height: var(--body-line); }
        .language { margin: -11px 0 var(--u2) 0; text-align: right; font-size: var(--meta-size);
                    color: var(--text-muted); }
    "}
}

/// How big a heading is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Headings {
    /// The first two levels above the text's size, each a step smaller:
    /// a page, a message.
    Scaled,
    /// Every level at the text's size, in bold: a post among posts.
    AsText,
}

/// Markdown as elements, a link telling `on_link` where it points, where
/// one is given.
pub fn render(source: &str, headings: Headings, on_link: Option<Callback<String>>) -> El {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // The elements open at this point of the text, innermost last.
    let body = el("div").class(styles::BODY);
    if headings == Headings::AsText {
        body.class(styles::PLAIN_HEADINGS);
    }
    let mut open = vec![body];
    // The list items open, innermost last: a task's marks its item.
    let mut items: Vec<El> = Vec::new();
    // The table's columns' alignments, whether its cells are its head's,
    // and the column the next cell is in.
    let (mut aligned, mut in_head, mut column) = (Vec::<Alignment>::new(), false, 0usize);
    for event in Parser::new_ext(source, options) {
        let top = *open.last().expect("the body");
        match event {
            Event::Start(tag) => {
                let element = match tag {
                    Tag::Paragraph => el("p"),
                    Tag::Heading { level, .. } => el(match level {
                        HeadingLevel::H1 => "h1",
                        HeadingLevel::H2 => "h2",
                        _ => "h3",
                    }),
                    Tag::BlockQuote(_) => el("blockquote"),
                    Tag::CodeBlock(kind) => {
                        let (code, pre) = (el("code"), el("pre"));
                        // A fenced block names its language above its code,
                        // as gpui-component's Markdown does.
                        if let CodeBlockKind::Fenced(language) = kind
                            && !language.is_empty()
                        {
                            pre.child(el("div").class(styles::LANGUAGE).text(&*language));
                        }
                        pre.child(code);
                        top.child(pre);
                        // Text goes into the `code`; the `pre` is its box.
                        open.push(code);
                        continue;
                    }
                    Tag::List(Some(_)) => el("ol"),
                    Tag::List(None) => el("ul"),
                    Tag::Item => {
                        let item = el("li");
                        items.push(item);
                        item
                    }
                    Tag::Emphasis => el("em"),
                    Tag::Strong => el("strong"),
                    Tag::Strikethrough => el("s"),
                    Tag::Link { dest_url, .. } => {
                        let target = dest_url.to_string();
                        el("span").class(crate::LINK).on("click", move |_| {
                            if let Some(on_link) = on_link {
                                on_link.run(target.clone());
                            }
                        })
                    }
                    Tag::Table(alignments) => {
                        aligned = alignments;
                        el("table")
                    }
                    Tag::TableHead => {
                        (in_head, column) = (true, 0);
                        el("tr")
                    }
                    Tag::TableRow => {
                        column = 0;
                        el("tr")
                    }
                    Tag::TableCell => {
                        let cell = el(if in_head { "th" } else { "td" });
                        let align = match aligned.get(column) {
                            Some(Alignment::Center) => Some("center"),
                            Some(Alignment::Right) => Some("right"),
                            Some(Alignment::Left) => Some("left"),
                            _ => None,
                        };
                        if let Some(align) = align {
                            cell.attr("style", format!("text-align: {align}"));
                        }
                        column += 1;
                        cell
                    }
                    _ => el("span"),
                };
                top.child(element);
                open.push(element);
            }
            Event::End(TagEnd::Paragraph | TagEnd::Item) if open.len() == 1 => {}
            Event::End(end) => {
                if end == TagEnd::TableHead {
                    in_head = false;
                }
                if end == TagEnd::Item {
                    items.pop();
                }
                if open.len() > 1 {
                    open.pop();
                }
            }
            Event::Text(text) => {
                top.text(&*text);
            }
            Event::Code(code) => {
                top.child(el("code").text(&*code));
            }
            Event::SoftBreak => {
                top.text(" ");
            }
            Event::HardBreak => {
                top.child(el("br"));
            }
            Event::Rule => {
                top.child(el("hr"));
            }
            Event::TaskListMarker(done) => {
                if let Some(item) = items.last() {
                    item.class(styles::TASK_ITEM);
                    if done {
                        item.class(styles::DONE);
                    }
                }
                let task = el("span").class(styles::TASK);
                if done {
                    task.class(styles::DONE).text("✓");
                }
                top.child(task);
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                top.text(&*html);
            }
            _ => {}
        }
    }
    open[0]
}
