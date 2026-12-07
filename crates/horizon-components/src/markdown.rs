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
    draw(source, headings, on_link, highlights, None)
}

/// What the links of Markdown drawn with [`render_with_bare_urls`] tell.
#[derive(Clone, Copy)]
pub struct Links {
    /// A link clicked: its target.
    pub open: Callback<String>,
    /// The target of the link the pointer is on, where the link's text is
    /// not its target, and none as the pointer leaves it: what a click on
    /// it would open, for a person to see first.
    pub target: Callback<Option<String>>,
    /// Whether a link whose target is not an HTTP(S) URL is one `open` is
    /// told of too: one that is not is drawn as the text it shows.
    pub also: Callback<String, bool>,
    /// What an image is drawn as, by its target: none for one drawn as a
    /// link is (its text, which opens its target where that is opened).
    pub image: Callback<String, Option<El>>,
}

/// Markdown whose links are clickable: the explicit ones, and the HTTP(S)
/// URLs written out in its text, which `links` is told of; its images are
/// what `links` draws them as. A URL written
/// out is a URL whole: Markdown's own syntax within it is its text, not an
/// element.
pub fn render_with_bare_urls(source: &str, headings: Headings, links: Links) -> El {
    draw(source, headings, Some(links.open), &[], Some(links))
}

/// `text`, plain, into `into`: each HTTP(S) URL written out in it a link
/// `on_link` is told of.
pub fn linkify_text(into: El, text: &str, on_link: Callback<String>) -> El {
    let mut drawn = 0;
    while let Some(url) = next_url(text, drawn) {
        if url.start > drawn {
            into.text(&text[drawn..url.start]);
        }
        let shown = &text[url.clone()];
        link_url(into, shown, on_link);
        drawn = url.end;
    }
    if drawn < text.len() {
        into.text(&text[drawn..]);
    }
    into
}

/// The first HTTP(S) URL written out in `text` at or after `from`: the
/// bytes it is.
fn next_url(text: &str, from: usize) -> Option<Range<usize>> {
    let mut at = from;
    let mut before = text[..from].chars().next_back();
    while let Some(c) = text[at..].chars().next() {
        let begins = before.is_none_or(|before| !joins_url(before));
        if begins
            && matches!(c, 'h' | 'H')
            && let Some(prefix) = http_prefix_len(&text[at..])
        {
            let start = at + prefix;
            let end = start + url_tail_len(&text[start..]);
            if end > start {
                return Some(at..end);
            }
        }
        at += c.len_utf8();
        before = Some(c);
    }
    None
}

/// Whether a URL carries on from `c`, which then does not begin one: a
/// letter or a digit, or what a URL itself is written with.
fn joins_url(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '+' | '-' | '.')
}

fn http_prefix_len(text: &str) -> Option<usize> {
    ["https://", "http://"].into_iter().find_map(|prefix| {
        text.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            .then_some(prefix.len())
    })
}

/// Where an HTTP(S) URL's tail ends in `text`, the bytes just after its
/// `http://` or `https://`: at the first space, and short of a mark of
/// punctuation that ends what the URL is written in, unless the URL goes on
/// after it.
fn url_tail_len(text: &str) -> usize {
    let mut brackets = Vec::new();
    let mut end = 0;
    for (at, c) in text.char_indices() {
        match c {
            '"' | '<' | '>' | '`' | '\\' | '“' | '”' | '‘' | '’' | '。' | '、' => break,
            c if c.is_whitespace() || c.is_control() => break,
            '(' => brackets.push(')'),
            '[' => brackets.push(']'),
            '{' => brackets.push('}'),
            ')' | ']' | '}' if brackets.pop() != Some(c) => break,
            // (An apostrophe within a word, as in `O'Reilly`, is the URL's;
            // so is emphasis's mark within one, and not the one that closes
            // the emphasis the URL is in.)
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '~' => continue,
            _ => {}
        }
        end = at + c.len_utf8();
    }
    end
}

/// The bytes of `source` that are HTTP(S) URLs written out in its text:
/// not within an explicit link, whose text and destination are the
/// author's, and not within code, whose text [`linkify_text`] reads.
fn bare_url_ranges(source: &str, options: Options) -> Vec<Range<usize>> {
    let (mut links, mut code) = (Vec::new(), Vec::new());
    let mut open: Vec<(bool, usize)> = Vec::new();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => open.push((true, range.start)),
            Event::Start(Tag::CodeBlock(_)) => open.push((false, range.start)),
            Event::Code(_) => code.push(range),
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((true, start)) = open.pop() {
                    links.push(start..range.end);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((false, start)) = open.pop() {
                    code.push(start..range.end);
                }
            }
            _ => {}
        }
    }
    let within = |held: &[Range<usize>], url: &Range<usize>| {
        held.iter()
            .any(|held| held.start < url.end && url.start < held.end)
    };
    let mut urls = Vec::new();
    let mut at = 0;
    while let Some(url) = next_url(source, at) {
        at = url.end;
        // (Markdown's own link within it is the author's, not a URL's.)
        if !source[url.clone()].contains(['[', ']'])
            && !within(&links, &url)
            && !within(&code, &url)
        {
            urls.push(url);
        }
    }
    urls
}

fn link(target: String, on_link: Option<Callback<String>>) -> El {
    el("span").class(crate::LINK).on("click", move |_| {
        if let Some(on_link) = on_link {
            on_link.run(target.clone());
        }
    })
}

/// Adds `text`, a URL written out in the source, to `into`: a link that
/// tells `on_link` the URL.
fn link_url(into: El, text: &str, on_link: Callback<String>) {
    into.child(link(text.to_owned(), Some(on_link)).text(text));
}

fn draw(
    source: &str,
    headings: Headings,
    on_link: Option<Callback<String>>,
    highlights: &[Highlight],
    links: Option<Links>,
) -> El {
    let bare_urls = links.map(|links| links.open);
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
        on_link,
        bare_urls,
        urls: if bare_urls.is_some() {
            bare_url_ranges(source, options)
        } else {
            Vec::new()
        },
        next_url: 0,
        url: None,
        in_link: false,
        on_target: links.map(|links| links.target),
        links,
        link: None,
    };
    let events = Parser::new_ext(source, options).into_offset_iter();
    let event = |(value, range)| drawing.event(value, range);
    if bare_urls.is_some() {
        TextMergeWithOffset::new(events).for_each(event);
    } else {
        events.for_each(event);
    }
    drawing.close_url();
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
    /// What a link tells, where a link tells anything.
    on_link: Option<Callback<String>>,
    /// What a URL written out in the text tells, where URLs are links.
    bare_urls: Option<Callback<String>>,
    /// The URLs written out in the source, in order, and the one after the
    /// last drawn.
    urls: Vec<Range<usize>>,
    next_url: usize,
    /// The URL being drawn: Markdown's syntax may part it over events.
    url: Option<OpenUrl>,
    in_link: bool,
    /// What is told of the target the pointer is on.
    on_target: Option<Callback<Option<String>>>,
    /// What the links and the images are, where URLs are links.
    links: Option<Links>,
    /// The explicit link being drawn: its target, and its text so far.
    link: Option<(String, String)>,
}

/// A URL of the source being drawn, and its text so far: the bytes it is,
/// where its text is drawn, the text, and the bytes of the source its text
/// has come to.
struct OpenUrl {
    source: Range<usize>,
    into: El,
    text: String,
    drawn_to: usize,
}

/// Whether `event` is a part of a line of text: what an item's own text
/// holds in an element of its own.
fn is_inline(event: &Event) -> bool {
    matches!(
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
    )
}

/// The source's `range` as an element keeps it in [`SOURCE`].
fn source_range(range: &Range<usize>) -> String {
    format!("{}-{}", range.start, range.end)
}

impl Drawing<'_> {
    fn top(&self) -> El {
        *self.open.last().expect("the body")
    }

    fn event(&mut self, event: Event, range: Range<usize>) {
        // A URL whose last byte an earlier event carried is drawn before
        // what comes after it.
        if self
            .url
            .as_ref()
            .is_some_and(|url| range.start >= url.source.end)
        {
            self.close_url();
        }
        if let Some((_, text)) = &mut self.code {
            match event {
                Event::Text(value) => {
                    text.push((value.to_string(), range));
                    return;
                }
                Event::End(TagEnd::CodeBlock) => {
                    self.end_code_block();
                    return;
                }
                _ => {}
            }
        }
        self.item_text(is_inline(&event), &range);
        let top = self.top();
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(TagEnd::Paragraph | TagEnd::Item) if self.open.len() == 1 => {}
            Event::End(end) => self.end(end),
            Event::Text(text) => {
                self.link_text(&text);
                self.text_with_urls(top, &text, range)
            }
            Event::Code(code) => {
                self.link_text(&code);
                let element = el("code");
                top.child(element);
                self.code_text(element, &code, range);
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
            Event::Html(html) | Event::InlineHtml(html) => self.text_with_urls(top, &html, range),
            _ => {}
        }
    }

    /// Makes the element a tag starts, and opens it: the source's `range`
    /// is what it draws.
    fn start(&mut self, tag: Tag, range: Range<usize>) {
        let top = self.top();
        // Markdown's syntax within a URL is that URL's own text: no element
        // is made for it, and the one it would be is open twice, so that
        // its end closes the same.
        if self.in_url(range.start) {
            self.open.push(top);
            return;
        }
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
                // A fenced block names its language above its code, as
                // gpui-component's Markdown does.
                if let CodeBlockKind::Fenced(language) = kind
                    && !language.is_empty()
                {
                    pre.child(el("div").class(styles::LANGUAGE).text(&*language));
                }
                pre.child(code);
                top.child(pre);
                code.attr(SOURCE, source_range(&range));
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
            Tag::Link { dest_url, .. } => self.start_link(&dest_url),
            Tag::Image { dest_url, .. } if self.links.is_some() => {
                match (self.links).and_then(|links| links.image.run(dest_url.to_string())) {
                    Some(image) => {
                        top.child(image);
                        // (What it is called is not drawn beside it.)
                        el("span").attr("style", "display: none")
                    }
                    None => self.start_link(&dest_url),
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
            element.attr(SOURCE, source_range(&range));
        }
        top.child(element);
        self.open.push(element);
    }

    /// The element of a link to `target`: one that tells of a click where
    /// its target is opened, and the text it shows where it is not.
    fn start_link(&mut self, target: &str) -> El {
        self.in_link = true;
        self.link = Some((target.to_string(), String::new()));
        if self.opened(target) {
            link(target.to_string(), self.on_link)
        } else {
            el("span")
        }
    }

    /// Whether a link to `target` is opened: any is where links are told
    /// as they are; where URLs written out are links too, an HTTP(S) one,
    /// and what else is said to be.
    fn opened(&self, target: &str) -> bool {
        match self.links {
            None => true,
            Some(links) => http_prefix_len(target).is_some() || links.also.run(target.to_string()),
        }
    }

    /// Closes what an end tag closes, saying where a link goes as its text
    /// is complete.
    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Link | TagEnd::Image => {
                self.in_link = false;
                // (An image that is called nothing is drawn as where it
                // is.)
                if let Some((target, text)) = &mut self.link
                    && text.is_empty()
                    && end == TagEnd::Image
                {
                    text.clone_from(target);
                    let target = target.clone();
                    self.top().text(&target);
                }
                // A link whose text is not where it goes tells where, while
                // the pointer is on it.
                if let (Some((target, text)), Some(on_target)) = (self.link.take(), self.on_target)
                    && text.trim() != target
                    && self.opened(&target)
                {
                    self.top()
                        .on("pointerenter", move |_| on_target.run(Some(target.clone())))
                        .on("pointerleave", move |_| on_target.run(None));
                }
            }
            TagEnd::TableHead => self.in_head = false,
            TagEnd::Item => {
                self.items.pop();
            }
            _ => {}
        }
        if self.open.len() > 1 {
            self.open.pop();
        }
    }

    /// Draws the code block that ends: its text, the line ending before its
    /// fence left out.
    fn end_code_block(&mut self) {
        let (code, mut text) = self.code.take().expect("a code block");
        if let Some((last, range)) = text.last_mut()
            && last.ends_with('\n')
        {
            last.pop();
            range.end -= 1;
        }
        for (value, range) in text {
            self.code_text(code, &value, range);
        }
        self.open.pop();
    }

    /// An item's own text is in an element of its own, which lays it out in
    /// lines as a paragraph does.
    fn item_text(&mut self, inline: bool, range: &Range<usize>) {
        if inline && self.loose.is_none() && self.items.last() == Some(&self.top()) {
            let text = el("div");
            self.top().child(text);
            self.open.push(text);
            self.loose = Some((text, range.clone()));
        } else if let Some((text, held)) = self.loose.clone() {
            if self.top() == text && !inline {
                text.attr(SOURCE, source_range(&held));
                self.loose = None;
                self.open.pop();
            } else {
                self.loose = Some((text, held.start..held.end.max(range.end)));
            }
        }
    }

    /// Adds `text` to the text of the link being drawn, where one is.
    fn link_text(&mut self, text: &str) {
        if let Some((_, shown)) = &mut self.link {
            shown.push_str(text);
        }
    }

    /// Whether the source's `at` is within the URL being drawn.
    fn in_url(&self, at: usize) -> bool {
        self.url
            .as_ref()
            .is_some_and(|url| url.source.contains(&at))
    }

    /// Draws the URL being drawn, its text complete: the source's own bytes
    /// it has not had drawn yet are its own too.
    fn close_url(&mut self) {
        let Some(url) = self.url.take() else {
            return;
        };
        if let Some(on_link) = self.bare_urls {
            self.finish_url(url, on_link);
        }
    }

    /// Draws the URL being drawn, its text complete: the source's own bytes
    /// it has not had drawn yet are its own too.
    fn finish_url(&self, mut url: OpenUrl, on_link: Callback<String>) {
        if url.drawn_to < url.source.end {
            url.text
                .push_str(&self.source[url.drawn_to..url.source.end]);
        }
        link_url(url.into, &url.text, on_link);
    }

    /// `value`, the text of the source's `range`, into `into`: the URLs
    /// written out in it links.
    fn text_with_urls(&mut self, into: El, value: &str, range: Range<usize>) {
        let Some(on_link) = self.bare_urls else {
            self.text(into, value, range);
            return;
        };
        let (mut value, mut from, to) = (value, range.start, range.end);
        // What a URL begun before this text still has of it here: the
        // source's syntax between the two, and all of this text, or its
        // start.
        if let Some(mut url) = self.url.take() {
            let split = value_index(self.source, from..to, value, url.source.end);
            if from > url.drawn_to {
                url.text.push_str(&self.source[url.drawn_to..from]);
            }
            url.text.push_str(&value[..split]);
            url.drawn_to = if split == value.len() {
                to
            } else {
                url.source.end
            };
            if split == value.len() && to < url.source.end {
                self.url = Some(url);
                return;
            }
            from = url.source.end;
            self.finish_url(url, on_link);
            value = &value[split..];
        }
        loop {
            while self
                .urls
                .get(self.next_url)
                .is_some_and(|url| url.end <= from)
            {
                self.next_url += 1;
            }
            let next = (self.urls.get(self.next_url))
                .cloned()
                .filter(|url| url.start < to);
            let Some(url) = next else {
                into.text(value);
                return;
            };
            self.next_url += 1;
            let start = value_index(self.source, from..to, value, url.start);
            if start > 0 {
                into.text(&value[..start]);
            }
            let rest = &value[start..];
            if url.end > to {
                self.url = Some(OpenUrl {
                    source: url,
                    into,
                    text: rest.to_owned(),
                    drawn_to: to,
                });
                return;
            }
            let end = value_index(self.source, url.start..to, rest, url.end);
            let shown = &rest[..end];
            link_url(into, shown, on_link);
            value = &rest[end..];
            from = url.end;
            if value.is_empty() {
                return;
            }
        }
    }

    /// `value`, text of the source's `range` in code, into `into`: its
    /// URLs links too, where URLs are links.
    fn code_text(&self, into: El, value: &str, range: Range<usize>) {
        match self.bare_urls {
            Some(on_link) if !self.in_link => {
                linkify_text(into, value, on_link);
            }
            _ => self.text(into, value, range),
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
        // The text in runs, each drawn as its class changes.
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
        for (at, character) in source_bytes(self.source, &range, value) {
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

/// Each character of `value`, the text of the source's `range`, with the
/// byte of the source it is at: the next equal one, so the syntax around it
/// is passed over, or where the last left off for one with none (a decoded
/// entity, a line ending drawn as a space).
fn source_bytes<'a>(
    source: &'a str,
    range: &'a Range<usize>,
    value: &'a str,
) -> impl Iterator<Item = (usize, char)> + 'a {
    let held = &source[range.clone()];
    let mut cursor = 0;
    value.chars().map(move |character| {
        let at = match held[cursor..].find(character) {
            Some(found) => {
                let at = range.start + cursor + found;
                cursor += found + character.len_utf8();
                at
            }
            None => range.start + cursor,
        };
        (at, character)
    })
}

/// Where the source's `at` falls in `value`, the text of the source's
/// `range`: each character at the next equal one of the source, as
/// [`source_bytes`] finds them.
fn value_index(source: &str, range: Range<usize>, value: &str, at: usize) -> usize {
    let mut bytes = 0;
    for (position, character) in source_bytes(source, &range, value) {
        if position >= at {
            return bytes;
        }
        bytes += character.len_utf8();
    }
    value.len()
}
