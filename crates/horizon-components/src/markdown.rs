//! Markdown as elements of the document, drawn the same wherever it is
//! placed: an agent's message, a post, a Markdown file.

use std::ops::Range;

use horizon_ui::{Callback, Class, El, el};
use pulldown_cmark::utils::TextMergeWithOffset;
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
            pre code { display: block; background: transparent; }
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

/// The attribute an element that lays out lines of text keeps the bytes
/// of the source it was drawn from in, as `start-end`: a paragraph, a
/// heading, a table's cell, a code block's code, an item's text. Its text
/// is the source's, in order, without the Markdown's syntax.
pub const SOURCE: &str = "data-source";

/// A part of the source whose text is drawn in classes of its own: its
/// bytes, and the classes. Where two cover a character, the later one's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub source: Range<usize>,
    pub classes: Vec<Class>,
}

/// Markdown as elements, a link telling `on_link` where it points, where
/// one is given.
pub fn render(source: &str, headings: Headings, on_link: Option<Callback<String>>) -> El {
    render_highlighted(source, headings, on_link, &[])
}

/// [`render`], with the parts of the source `highlights` names drawn in
/// their classes.
pub fn render_highlighted(
    source: &str,
    headings: Headings,
    on_link: Option<Callback<String>>,
    highlights: &[Highlight],
) -> El {
    draw(source, headings, on_link, highlights, false)
}

/// Markdown with explicit HTTP(S) links and bare HTTP(S) URLs both clickable.
pub fn render_with_bare_urls(source: &str, headings: Headings, on_link: Callback<String>) -> El {
    draw(source, headings, Some(on_link), &[], true)
}

/// Append plain text, turning bare HTTP(S) URLs into clickable spans.
pub fn linkify_text(into: El, mut text: &str, on_link: Callback<String>) -> El {
    let mut start = 0;
    let mut previous = None;
    while let Some(c) = text[start..].chars().next() {
        let at_boundary = previous.is_none_or(|c: char| {
            !c.is_ascii_alphanumeric() && !matches!(c, '_' | '/' | '+' | '-' | '.')
        });
        if matches!(c, 'h' | 'H')
            && at_boundary
            && let Some(prefix) = http_prefix_len(&text[start..])
        {
            let after_prefix = start + prefix;
            let end = after_prefix + url_tail_len(&text[after_prefix..]);
            if end > after_prefix {
                if start > 0 {
                    into.text(&text[..start]);
                }
                let url = &text[start..end];
                into.child(link(url.to_owned(), Some(on_link)).text(url));
                text = &text[end..];
                start = 0;
                previous = url.chars().next_back();
                continue;
            }
        }
        start += c.len_utf8();
        previous = Some(c);
    }
    if !text.is_empty() {
        into.text(text);
    }
    into
}

fn http_prefix_len(text: &str) -> Option<usize> {
    ["https://", "http://"].into_iter().find_map(|prefix| {
        text.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            .then_some(prefix.len())
    })
}

fn url_tail_len(text: &str) -> usize {
    let mut brackets = Vec::new();
    let mut end = 0;
    for (at, c) in text.char_indices() {
        match c {
            '"' | '\'' | '<' | '>' | '`' | '“' | '”' | '‘' | '’' | '。' | '、' => break,
            c if c.is_whitespace() || c.is_control() => break,
            '(' => brackets.push(')'),
            '[' => brackets.push(']'),
            '{' => brackets.push('}'),
            ')' | ']' | '}' if brackets.pop() != Some(c) => break,
            '.' | ',' | ';' | ':' | '!' | '?' => continue,
            _ => {}
        }
        end = at + c.len_utf8();
    }
    end
}

fn link(target: String, on_link: Option<Callback<String>>) -> El {
    el("span").class(crate::LINK).on("click", move |_| {
        if let Some(on_link) = on_link {
            on_link.run(target.clone());
        }
    })
}

fn draw(
    source: &str,
    headings: Headings,
    on_link: Option<Callback<String>>,
    highlights: &[Highlight],
    bare_urls: bool,
) -> El {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let body = el("div").class(styles::BODY);
    if headings == Headings::AsText {
        body.class(styles::PLAIN_HEADINGS);
    }
    let mut drawing = Drawing {
        source,
        highlights,
        open: vec![body],
        items: Vec::new(),
        loose: None,
        code: None,
        aligned: Vec::new(),
        in_head: false,
        column: 0,
        bare_urls: if bare_urls { on_link } else { None },
        in_link: false,
    };
    let events = Parser::new_ext(source, options).into_offset_iter();
    let event = |(value, range)| drawing.event(value, range, on_link);
    if bare_urls {
        TextMergeWithOffset::new(events).for_each(event);
    } else {
        events.for_each(event);
    }
    body
}

/// A run of text, and the bytes of the source it is.
type Run = (String, Range<usize>);

/// Where the drawing of a text is.
struct Drawing<'a> {
    source: &'a str,
    highlights: &'a [Highlight],
    /// The elements open at this point of the text, innermost last.
    open: Vec<El>,
    /// The list items open, innermost last: a task's marks its item.
    items: Vec<El>,
    /// An item's own text, outside a paragraph (a tight list's), as it is
    /// drawn: the element it is in, and the bytes it has come to so far.
    loose: Option<(El, Range<usize>)>,
    /// A code block's code, and its text so far: drawn once it ends, the
    /// line ending before the fence left out.
    code: Option<(El, Vec<Run>)>,
    /// The table's columns' alignments, whether its cells are its head's,
    /// and the column the next cell is in.
    aligned: Vec<Alignment>,
    in_head: bool,
    column: usize,
    bare_urls: Option<Callback<String>>,
    in_link: bool,
}

impl Drawing<'_> {
    fn top(&self) -> El {
        *self.open.last().expect("the body")
    }

    fn event(&mut self, event: Event, range: Range<usize>, on_link: Option<Callback<String>>) {
        if let Some((_, text)) = &mut self.code {
            match event {
                Event::Text(value) => {
                    text.push((value.to_string(), range));
                    return;
                }
                Event::End(TagEnd::CodeBlock) => {
                    let (code, mut text) = self.code.take().expect("a code block");
                    if let Some((last, range)) = text.last_mut()
                        && last.ends_with('\n')
                    {
                        last.pop();
                        range.end -= 1;
                    }
                    for (value, range) in text {
                        self.inline_text(code, &value, range);
                    }
                    self.open.pop();
                    return;
                }
                _ => {}
            }
        }
        // An item's own text is in an element of its own, which lays it
        // out in lines as a paragraph does.
        let inline = matches!(
            event,
            Event::Text(_)
                | Event::Code(_)
                | Event::SoftBreak
                | Event::HardBreak
                | Event::TaskListMarker(_)
                | Event::InlineHtml(_)
                | Event::Start(
                    Tag::Emphasis
                        | Tag::Strong
                        | Tag::Strikethrough
                        | Tag::Link { .. }
                        | Tag::Image { .. }
                )
        );
        if inline && self.loose.is_none() && self.items.last() == Some(&self.top()) {
            let text = el("div");
            self.top().child(text);
            self.open.push(text);
            self.loose = Some((text, range.start..range.end));
        } else if let Some((text, held)) = self.loose.clone() {
            if self.top() == text && !inline {
                text.attr(SOURCE, format!("{}-{}", held.start, held.end));
                self.loose = None;
                self.open.pop();
            } else {
                self.loose = Some((text, held.start..held.end.max(range.end)));
            }
        }
        let top = self.top();
        match event {
            Event::Start(tag) => {
                let lines = matches!(tag, Tag::Paragraph | Tag::Heading { .. } | Tag::TableCell);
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
                        code.attr(SOURCE, format!("{}-{}", range.start, range.end));
                        // Text goes into the `code`; the `pre` is its box.
                        self.open.push(code);
                        self.code = Some((code, Vec::new()));
                        return;
                    }
                    Tag::List(Some(start)) => {
                        let list = el("ol");
                        if start != 1 {
                            list.attr("start", start.to_string());
                        }
                        list
                    }
                    Tag::List(None) => el("ul"),
                    Tag::Item => {
                        let item = el("li");
                        self.items.push(item);
                        item
                    }
                    Tag::Emphasis => el("em"),
                    Tag::Strong => el("strong"),
                    Tag::Strikethrough => el("s"),
                    Tag::Link { dest_url, .. } => {
                        self.in_link = true;
                        if self.bare_urls.is_some() && http_prefix_len(&dest_url).is_none() {
                            el("span")
                        } else {
                            link(dest_url.to_string(), on_link)
                        }
                    }
                    Tag::Table(alignments) => {
                        self.aligned = alignments;
                        el("table")
                    }
                    Tag::TableHead => {
                        (self.in_head, self.column) = (true, 0);
                        el("tr")
                    }
                    Tag::TableRow => {
                        self.column = 0;
                        el("tr")
                    }
                    Tag::TableCell => {
                        let cell = el(if self.in_head { "th" } else { "td" });
                        let align = match self.aligned.get(self.column) {
                            Some(Alignment::Center) => Some("center"),
                            Some(Alignment::Right) => Some("right"),
                            Some(Alignment::Left) => Some("left"),
                            _ => None,
                        };
                        if let Some(align) = align {
                            cell.attr("style", format!("text-align: {align}"));
                        }
                        self.column += 1;
                        cell
                    }
                    _ => el("span"),
                };
                if lines {
                    element.attr(SOURCE, format!("{}-{}", range.start, range.end));
                }
                top.child(element);
                self.open.push(element);
            }
            Event::End(TagEnd::Paragraph | TagEnd::Item) if self.open.len() == 1 => {}
            Event::End(end) => {
                if end == TagEnd::Link {
                    self.in_link = false;
                }
                if end == TagEnd::TableHead {
                    self.in_head = false;
                }
                if end == TagEnd::Item {
                    self.items.pop();
                }
                if self.open.len() > 1 {
                    self.open.pop();
                }
            }
            Event::Text(text) => self.inline_text(top, &text, range),
            Event::Code(code) => {
                let element = el("code");
                top.child(element);
                self.inline_text(element, &code, range);
            }
            Event::SoftBreak => self.text(top, " ", range),
            Event::HardBreak => {
                top.child(el("br"));
            }
            Event::Rule => {
                top.child(el("hr"));
            }
            Event::TaskListMarker(done) => {
                if let Some(item) = self.items.last() {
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
            Event::Html(html) | Event::InlineHtml(html) => self.inline_text(top, &html, range),
            _ => {}
        }
    }

    fn inline_text(&self, into: El, value: &str, range: Range<usize>) {
        if let Some(on_link) = self.bare_urls.filter(|_| !self.in_link) {
            linkify_text(into, value, on_link);
        } else {
            self.text(into, value, range);
        }
    }

    /// `value`, the text of the source's `range`, into `into`: the parts
    /// of it a highlight covers in its class.
    fn text(&self, into: El, value: &str, range: Range<usize>) {
        let covering = |at: usize| {
            (self.highlights.iter()).rposition(|highlight| highlight.source.contains(&at))
        };
        if !(self.highlights.iter()).any(|highlight| {
            highlight.source.start < range.end && range.start < highlight.source.end
        }) {
            into.text(value);
            return;
        }
        // Each character at the next equal one of the source, so the
        // syntax around it is passed over; one with none (a decoded
        // entity, a line ending drawn as a space) where the last left off.
        let source = &self.source[range.clone()];
        let mut cursor = 0;
        let mut run: (Option<usize>, String) = (None, String::new());
        let flush = |run: &mut (Option<usize>, String)| {
            let text = std::mem::take(&mut run.1);
            if text.is_empty() {
                return;
            }
            match run.0 {
                Some(index) => {
                    into.child(
                        el("span")
                            .class(self.highlights[index].classes.clone())
                            .text(text),
                    );
                }
                None => {
                    into.text(text);
                }
            }
        };
        for character in value.chars() {
            let at = match source[cursor..].find(character) {
                Some(found) => {
                    let at = range.start + cursor + found;
                    cursor += found + character.len_utf8();
                    at
                }
                None => range.start + cursor,
            };
            let index = covering(at);
            if index != run.0 {
                flush(&mut run);
                run.0 = index;
            }
            run.1.push(character);
        }
        flush(&mut run);
    }
}
