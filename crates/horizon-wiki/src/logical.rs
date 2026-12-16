//! A page's logical text: the text a reader sees, without Markdown syntax,
//! which comment anchors quote and count positions in (Unicode code points,
//! as Web Annotation's text selectors require). Defined here once, so the
//! shell's view and agents agree on it.
//!
//! It is built from pulldown-cmark's events of the page body with their
//! source offsets (`into_offset_iter`), parsed with the options the view
//! draws with (`horizon_markdown::options`): the events' text in document
//! order, with one `\n` between blocks and for a hard break. Every logical
//! character keeps the source byte range it came from, so a view converts
//! through source positions — a selection's source range to a logical range,
//! a stored logical range back to a source range — and its own rendered
//! string need not match this one.
//!
//! HTML and images are left out; a code block's text has neither its fence
//! nor its final newline.

use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogicalText {
    text: String,
    /// Per logical character, the source byte range it came from; empty for
    /// a separator the parser does not spell out.
    sources: Vec<Range<usize>>,
}

/// One unit a view draws on its own and places comment threads against:
/// a top-level block (a paragraph, a heading, a table, a code block…), or
/// one item of a top-level list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The block's bytes in the body.
    pub range: Range<usize>,
    /// For a list item, which top-level list it belongs to (counted in
    /// order), so a view can keep a list's items together.
    pub list: Option<usize>,
}

/// `body` split into [`Block`]s, in order, parsed as
/// [`LogicalText::of_markdown`] parses. A top-level list is split into its
/// items, each with its nested content; an item's own text keeps its
/// marker, and an ordered item its number.
pub fn page_blocks(body: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lists = 0usize;
    let mut depth = 0usize;
    let mut top_level_list: Option<usize> = None;
    for (event, range) in Parser::new_ext(body, horizon_markdown::options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if !is_block_start(&tag) {
                    continue;
                }
                if depth == 0 {
                    match tag {
                        Tag::List(_) => top_level_list = Some(lists),
                        _ => blocks.push(Block {
                            range: block_range(body, range),
                            list: None,
                        }),
                    }
                } else if depth == 1
                    && tag == Tag::Item
                    && let Some(list) = top_level_list
                {
                    blocks.push(Block {
                        range: block_range(body, range),
                        list: Some(list),
                    });
                }
                depth += 1;
            }
            Event::End(end) => {
                if !is_block_end(&end) {
                    continue;
                }
                depth = depth.saturating_sub(1);
                if depth == 0 && matches!(end, TagEnd::List(_)) && top_level_list.take().is_some() {
                    lists += 1;
                }
            }
            Event::Rule if depth == 0 => blocks.push(Block {
                range: block_range(body, range),
                list: None,
            }),
            _ => {}
        }
    }
    blocks
}

/// The block's bytes: from the start of its line (the parser's range may
/// begin after leading indentation), without the line ending that follows.
fn block_range(body: &str, mut range: Range<usize>) -> Range<usize> {
    let line_start = body[..range.start].rfind('\n').map_or(0, |at| at + 1);
    if body[line_start..range.start]
        .chars()
        .all(|c| c == ' ' || c == '\t')
    {
        range.start = line_start;
    }
    let bytes = body[range.clone()].as_bytes();
    if bytes.ends_with(b"\r\n") {
        range.end -= 2;
    } else if bytes.ends_with(b"\n") {
        range.end -= 1;
    }
    range
}

fn is_block_start(tag: &Tag) -> bool {
    matches!(
        tag,
        Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::BlockQuote(_)
            | Tag::CodeBlock(_)
            | Tag::List(_)
            | Tag::Item
            | Tag::FootnoteDefinition(_)
            | Tag::Table(_)
            | Tag::TableHead
            | Tag::TableRow
            | Tag::TableCell
            | Tag::HtmlBlock
    )
}

fn is_block_end(end: &TagEnd) -> bool {
    matches!(
        end,
        TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::CodeBlock
            | TagEnd::List(_)
            | TagEnd::Item
            | TagEnd::FootnoteDefinition
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell
            | TagEnd::HtmlBlock
    )
}

fn is_logical_block_start(tag: &Tag) -> bool {
    matches!(
        tag,
        Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::BlockQuote(_)
            | Tag::CodeBlock(_)
            | Tag::List(_)
            | Tag::Item
            | Tag::FootnoteDefinition(_)
            | Tag::Table(_)
            | Tag::TableHead
            | Tag::TableRow
            | Tag::TableCell
    )
}

fn is_logical_block_end(end: &TagEnd) -> bool {
    matches!(
        end,
        TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::CodeBlock
            | TagEnd::List(_)
            | TagEnd::Item
            | TagEnd::FootnoteDefinition
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell
    )
}

impl LogicalText {
    /// The logical text of a page body (the Markdown after its frontmatter).
    pub fn of_markdown(body: &str) -> Self {
        let mut builder = Builder {
            source: body,
            text: String::new(),
            sources: Vec::new(),
            images: 0,
            code: None,
        };
        for (event, range) in Parser::new_ext(body, horizon_markdown::options()).into_offset_iter()
        {
            builder.event(event, range);
        }
        while builder.text.ends_with('\n') {
            builder.text.pop();
            builder.sources.pop();
        }
        Self {
            text: builder.text,
            sources: builder.sources,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Length in characters (code points).
    pub fn len(&self) -> usize {
        self.sources.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// The characters `chars` (code point indices) as a string.
    pub fn slice(&self, chars: Range<usize>) -> String {
        self.text
            .chars()
            .skip(chars.start)
            .take(chars.end.saturating_sub(chars.start))
            .collect()
    }

    /// The source bytes the logical characters `chars` came from: from the
    /// first one's start to the last one's end. `None` when the range holds
    /// only separators or is out of bounds.
    pub fn source_range(&self, chars: Range<usize>) -> Option<Range<usize>> {
        let spans: Vec<&Range<usize>> = self
            .sources
            .get(chars)?
            .iter()
            .filter(|span| !span.is_empty())
            .collect();
        Some(spans.first()?.start..spans.last()?.end)
    }

    /// The logical characters whose source lies wholly inside `source`
    /// (bytes), from the first to the last; `None` when there are none.
    pub fn logical_range(&self, source: Range<usize>) -> Option<Range<usize>> {
        let inside = |span: &Range<usize>| {
            !span.is_empty() && span.start >= source.start && span.end <= source.end
        };
        let first = self.sources.iter().position(inside)?;
        let last = self.sources.iter().rposition(inside)?;
        Some(first..last + 1)
    }
}

struct Builder<'a> {
    source: &'a str,
    text: String,
    sources: Vec<Range<usize>>,
    /// How many images are open: their alt text is not text a reader sees.
    images: usize,
    /// The logical character count when the open code block began.
    code: Option<usize>,
}

impl Builder<'_> {
    fn event(&mut self, event: Event<'_>, range: Range<usize>) {
        if self.images > 0 {
            match event {
                Event::Start(Tag::Image { .. }) => self.images += 1,
                Event::End(TagEnd::Image) => self.images -= 1,
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(Tag::Image { .. }) => self.images = 1,
            Event::Start(tag) => {
                if is_logical_block_start(&tag) {
                    self.block_break();
                }
                if let Tag::CodeBlock(_) = tag {
                    self.code = Some(self.sources.len());
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(start) = self.code.take()
                    && self.sources.len() > start
                    && self.text.ends_with('\n')
                {
                    self.text.pop();
                    self.sources.pop();
                }
                self.block_break();
            }
            Event::End(end) => {
                if is_logical_block_end(&end) {
                    self.block_break();
                }
            }
            Event::Text(value) => self.push_value(&value, Some(range)),
            Event::Code(value) => self.push_value(&value, Some(range)),
            Event::SoftBreak => {
                let source = self.source;
                let ending = &source[range.clone()];
                let value = if ending.contains('\n') { ending } else { "\n" };
                self.push_value(value, Some(range));
            }
            Event::HardBreak => self.push_separator(),
            Event::Rule => {
                self.block_break();
                self.block_break();
            }
            Event::Html(_) | Event::InlineHtml(_) | Event::TaskListMarker(_) => {}
            _ => {}
        }
    }

    /// Appends `value`, aligning each character with the next equal
    /// character of the node's source span, so escapes, entities and code
    /// fences in the source are skipped over. A character with no match
    /// (a decoded entity) takes an empty range at the cursor.
    fn push_value(&mut self, value: &str, span: Option<Range<usize>>) {
        let span = span.unwrap_or(0..0);
        let source = &self.source[span.clone()];
        let mut cursor = 0;
        for ch in value.chars() {
            match source[cursor..].find(ch) {
                Some(found) => {
                    let start = span.start + cursor + found;
                    let end = start + ch.len_utf8();
                    self.sources.push(start..end);
                    cursor += found + ch.len_utf8();
                }
                None => {
                    let at = span.start + cursor;
                    self.sources.push(at..at);
                }
            }
            self.text.push(ch);
        }
    }

    fn push_separator(&mut self) {
        let at = self.sources.last().map_or(0, |span| span.end);
        self.text.push('\n');
        self.sources.push(at..at);
    }

    /// One `\n` between blocks, never two, and none at the start.
    fn block_break(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push_separator();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_left_out_and_blocks_are_separated_once() {
        let logical =
            LogicalText::of_markdown("# Sandbox\n\nThe **helper** runs `nono`.\n\n- one\n- two\n");
        assert_eq!(logical.as_str(), "Sandbox\nThe helper runs nono.\none\ntwo");
    }

    #[test]
    fn every_character_maps_back_to_its_source() {
        let body = "Use **bold** and `code`.";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "Use bold and code.");
        // "bold": logical 4..8 sits inside the `**` in the source.
        let source = logical.source_range(4..8).unwrap();
        assert_eq!(&body[source.clone()], "bold");
        assert_eq!(logical.logical_range(source), Some(4..8));
        // A selection spanning the delimiters maps to the same characters.
        assert_eq!(logical.logical_range(4..12), Some(4..8));
    }

    #[test]
    fn positions_are_code_points_and_escapes_are_skipped() {
        let body = "日本語の\\*説明\\*です";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "日本語の*説明*です");
        assert_eq!(logical.len(), 10);
        assert_eq!(logical.slice(4..8), "*説明*");
        let source = logical.source_range(5..7).unwrap();
        assert_eq!(&body[source], "説明");
    }

    #[test]
    fn a_code_blocks_content_is_not_found_in_its_language() {
        // ("use" has letters of "rust".)
        let body = "```rust\nuse x;\n```";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "use x;");
        assert_eq!(&body[logical.source_range(0..6).unwrap()], "use x;");
    }

    #[test]
    fn code_blocks_keep_their_content_without_the_fence() {
        let body = "Run:\n\n```sh\ncargo test\n```\n\nDone.";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "Run:\ncargo test\nDone.");
        let start = logical.as_str().find("cargo").unwrap();
        let source = logical.source_range(start..start + 10).unwrap();
        assert_eq!(&body[source], "cargo test");
    }

    #[test]
    fn a_page_splits_into_blocks_and_lists_into_their_items() {
        let body =
            "# Title\n\nOne paragraph.\n\n- a\n- b\n  - nested\n\n3. c\n4. d\n\n```sh\nx\n```\n";
        let blocks: Vec<(&str, Option<usize>)> = page_blocks(body)
            .into_iter()
            .map(|block| (body[block.range].trim_end(), block.list))
            .collect();
        assert_eq!(
            blocks,
            [
                ("# Title", None),
                ("One paragraph.", None),
                ("- a", Some(0)),
                ("- b\n  - nested", Some(0)),
                ("3. c", Some(1)),
                ("4. d", Some(1)),
                ("```sh\nx\n```", None),
            ]
        );
    }

    #[test]
    fn separators_alone_have_no_source() {
        let logical = LogicalText::of_markdown("a\n\nb");
        assert_eq!(logical.as_str(), "a\nb");
        assert_eq!(logical.source_range(1..2), None);
        assert_eq!(logical.source_range(0..3), Some(0..4));
    }

    #[test]
    fn a_table_row_with_more_cells_than_its_header_drops_the_extra_cells() {
        let body = "| a | b |\n| - | - |\n| `x || y` | d | e |\n";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "a\nb\n`x");
        assert!(!logical.as_str().contains('y'));
        assert!(!logical.as_str().contains('d'));
        assert!(!logical.as_str().contains('e'));
    }

    #[test]
    fn soft_breaks_stay_newlines_and_hard_breaks_are_a_single_newline() {
        let body = "soft\nline\n\nhard  \nline\n\nback\\\nslash\n";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "soft\nline\nhard\nline\nback\nslash");
        assert_eq!(&body[logical.source_range(4..5).unwrap()], "\n");
        let hard = logical.as_str().find("hard").unwrap() + 4;
        assert_eq!(logical.source_range(hard..hard + 1), None);
        assert_eq!(LogicalText::of_markdown("a\r\nb").as_str(), "a\r\nb");
    }

    #[test]
    fn entities_decode_and_escapes_are_skipped_in_the_source() {
        let body = "a &amp; b &copy; c &#65; d \\* e";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "a & b © c A d * e");
        let at = |ch: char| logical.as_str().chars().position(|c| c == ch).unwrap();
        let amp = at('&');
        assert_eq!(&body[logical.source_range(amp..amp + 1).unwrap()], "&");
        let copy = at('©');
        assert_eq!(logical.source_range(copy..copy + 1), None);
        let letter = at('A');
        assert_eq!(logical.source_range(letter..letter + 1), None);
        let star = at('*');
        assert_eq!(&body[logical.source_range(star..star + 1).unwrap()], "*");
        let escape = body.find("\\*").unwrap();
        assert_eq!(
            logical.logical_range(escape..escape + 2),
            Some(star..star + 1)
        );
    }

    #[test]
    fn nested_lists_keep_their_items_on_their_own_lines() {
        let body = "- one\n  - a\n    - i\n- two\n\n1. x\n   1. y\n";
        let logical = LogicalText::of_markdown(body);
        assert_eq!(logical.as_str(), "one\na\ni\ntwo\nx\ny");
        let blocks: Vec<(&str, Option<usize>)> = page_blocks(body)
            .into_iter()
            .map(|block| (body[block.range].trim_end(), block.list))
            .collect();
        assert_eq!(
            blocks,
            [
                ("- one\n  - a\n    - i", Some(0)),
                ("- two", Some(0)),
                ("1. x\n   1. y", Some(1)),
            ]
        );
    }
}
