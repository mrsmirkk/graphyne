//! Markdown for the preview: CommonMark with GitHub's tables, task lists, strikethrough and
//! alerts (`> [!NOTE]`), parsed by pulldown-cmark into blocks the preview draws. Every block
//! knows its first source line (the preview follows the editor's scrolling by it).

use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// The target of the link this text is in.
    pub link: Option<String>,
}

/// A run of text with one style.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

/// GitHub's `> [!NOTE]` kinds of quote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    /// A task list item: done or not.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading { level: u8, spans: Vec<Span>, line: usize },
    Paragraph { spans: Vec<Span>, line: usize },
    /// Fenced or indented code; `lang` is the fence's word ("rust"), may be empty.
    Code { lang: String, text: String, line: usize },
    Quote { alert: Option<Alert>, blocks: Vec<Block>, line: usize },
    /// `start`: the first number of an ordered list.
    List { start: Option<u64>, items: Vec<ListItem>, line: usize },
    Table { align: Vec<Align>, head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>>, line: usize },
    Rule { line: usize },
    /// An image (`url` as written: a path relative to the file, or a web address).
    Image { url: String, alt: String, link: Option<String>, line: usize },
    /// Raw HTML, shown as text.
    Html { text: String, line: usize },
}

impl Block {
    pub fn line(&self) -> usize {
        match self {
            Block::Heading { line, .. }
            | Block::Paragraph { line, .. }
            | Block::Code { line, .. }
            | Block::Quote { line, .. }
            | Block::List { line, .. }
            | Block::Table { line, .. }
            | Block::Rule { line }
            | Block::Image { line, .. }
            | Block::Html { line, .. } => *line,
        }
    }
}

/// The plain text of spans.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// GitHub's anchor for a heading: "Run & Debug" → "run--debug".
pub fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { Some(c) } else if c == ' ' { Some('-') } else { None })
        .collect()
}

enum Frame {
    /// Blocks in the document, a quote or a list item.
    Blocks { blocks: Vec<Block>, quote: Option<(Option<Alert>, usize)>, task: Option<bool> },
    List { start: Option<u64>, items: Vec<ListItem>, line: usize },
    /// A paragraph (`implicit`: text right in a tight list's item) or a heading.
    Inline { level: Option<u8>, spans: Vec<Span>, line: usize, implicit: bool },
    Code { lang: String, text: String, line: usize },
    Html { text: String, line: usize },
    Table { align: Vec<Align>, head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>>, line: usize, in_head: bool },
    Row(Vec<Vec<Span>>),
    Cell(Vec<Span>),
    Image { url: String, alt: String, line: usize },
}

#[derive(Default)]
struct Builder {
    stack: Vec<Frame>,
    bold: u32,
    italic: u32,
    strike: u32,
    links: Vec<String>,
}

impl Builder {
    fn style(&self, code: bool) -> Style {
        Style { bold: self.bold > 0, italic: self.italic > 0, strike: self.strike > 0, code, link: self.links.last().cloned() }
    }

    /// Add a finished block to the nearest container (closing an implicit paragraph first).
    fn push_block(&mut self, block: Block) {
        self.close_implicit();
        for frame in self.stack.iter_mut().rev() {
            if let Frame::Blocks { blocks, .. } = frame {
                blocks.push(block);
                return;
            }
        }
    }

    fn close_implicit(&mut self) {
        if matches!(self.stack.last(), Some(Frame::Inline { implicit: true, .. })) {
            if let Some(Frame::Inline { spans, line, .. }) = self.stack.pop() {
                if !spans.is_empty() {
                    self.push_block(Block::Paragraph { spans, line });
                }
            }
        }
    }

    /// Text inside an inline frame: the current paragraph, heading, cell or image's alt text.
    fn inline(&mut self, span: Span, line: usize) {
        match self.stack.last_mut() {
            Some(Frame::Inline { spans, .. }) | Some(Frame::Cell(spans)) => push_span(spans, span),
            Some(Frame::Image { alt, .. }) => alt.push_str(&span.text),
            Some(Frame::Code { text, .. }) | Some(Frame::Html { text, .. }) => text.push_str(&span.text),
            // Text right in a tight list's item: an implicit paragraph.
            _ => self.stack.push(Frame::Inline { level: None, spans: vec![span], line, implicit: true }),
        }
    }

    fn start(&mut self, tag: Tag, line: usize) {
        match tag {
            Tag::Paragraph => {
                self.close_implicit();
                self.stack.push(Frame::Inline { level: None, spans: Vec::new(), line, implicit: false });
            }
            Tag::Heading { level, .. } => {
                self.close_implicit();
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.stack.push(Frame::Inline { level: Some(level), spans: Vec::new(), line, implicit: false });
            }
            Tag::BlockQuote(kind) => {
                self.close_implicit();
                let alert = kind.map(|k| match k {
                    BlockQuoteKind::Note => Alert::Note,
                    BlockQuoteKind::Tip => Alert::Tip,
                    BlockQuoteKind::Important => Alert::Important,
                    BlockQuoteKind::Warning => Alert::Warning,
                    BlockQuoteKind::Caution => Alert::Caution,
                });
                self.stack.push(Frame::Blocks { blocks: Vec::new(), quote: Some((alert, line)), task: None });
            }
            Tag::CodeBlock(kind) => {
                self.close_implicit();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.split([' ', ',', '{']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.stack.push(Frame::Code { lang, text: String::new(), line });
            }
            Tag::HtmlBlock => {
                self.close_implicit();
                self.stack.push(Frame::Html { text: String::new(), line });
            }
            Tag::List(start) => {
                self.close_implicit();
                self.stack.push(Frame::List { start, items: Vec::new(), line });
            }
            Tag::Item => self.stack.push(Frame::Blocks { blocks: Vec::new(), quote: None, task: None }),
            Tag::Table(align) => {
                let align = align
                    .into_iter()
                    .map(|a| match a {
                        Alignment::None => Align::None,
                        Alignment::Left => Align::Left,
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Right,
                    })
                    .collect();
                self.stack.push(Frame::Table { align, head: Vec::new(), rows: Vec::new(), line, in_head: false });
            }
            Tag::TableHead => {
                if let Some(Frame::Table { in_head, .. }) = self.stack.last_mut() {
                    *in_head = true;
                }
                self.stack.push(Frame::Row(Vec::new()));
            }
            Tag::TableRow => self.stack.push(Frame::Row(Vec::new())),
            Tag::TableCell => self.stack.push(Frame::Cell(Vec::new())),
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.links.push(dest_url.to_string()),
            Tag::Image { dest_url, .. } => self.stack.push(Frame::Image { url: dest_url.to_string(), alt: String::new(), line }),
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph | TagEnd::Heading(_) => {
                if let Some(Frame::Inline { level, spans, line, .. }) = self.stack.pop() {
                    if spans.iter().any(|s| !s.text.trim().is_empty()) || level.is_some() {
                        self.push_block(match level {
                            Some(level) => Block::Heading { level, spans: trim_spans(spans), line },
                            None => Block::Paragraph { spans: trim_spans(spans), line },
                        });
                    }
                }
            }
            TagEnd::BlockQuote(_) => {
                self.close_implicit();
                if let Some(Frame::Blocks { blocks, quote: Some((alert, line)), .. }) = self.stack.pop() {
                    self.push_block(Block::Quote { alert, blocks, line });
                }
            }
            TagEnd::CodeBlock => {
                if let Some(Frame::Code { lang, text, line }) = self.stack.pop() {
                    self.push_block(Block::Code { lang, text: text.trim_end_matches('\n').to_string(), line });
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(Frame::Html { text, line }) = self.stack.pop() {
                    if !text.trim().is_empty() {
                        self.push_block(Block::Html { text: text.trim_end().to_string(), line });
                    }
                }
            }
            TagEnd::Item => {
                self.close_implicit();
                if let Some(Frame::Blocks { blocks, task, .. }) = self.stack.pop() {
                    if let Some(Frame::List { items, .. }) = self.stack.last_mut() {
                        items.push(ListItem { task, blocks });
                    }
                }
            }
            TagEnd::List(_) => {
                if let Some(Frame::List { start, items, line }) = self.stack.pop() {
                    self.push_block(Block::List { start, items, line });
                }
            }
            TagEnd::TableCell => {
                if let Some(Frame::Cell(spans)) = self.stack.pop() {
                    if let Some(Frame::Row(cells)) = self.stack.last_mut() {
                        cells.push(trim_spans(spans));
                    }
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(Frame::Row(cells)) = self.stack.pop() {
                    if let Some(Frame::Table { head, rows, in_head, .. }) = self.stack.last_mut() {
                        if *in_head {
                            *head = cells;
                            *in_head = false;
                        } else {
                            rows.push(cells);
                        }
                    }
                }
            }
            TagEnd::Table => {
                if let Some(Frame::Table { align, head, rows, line, .. }) = self.stack.pop() {
                    self.push_block(Block::Table { align, head, rows, line });
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
            }
            TagEnd::Image => {
                if let Some(Frame::Image { url, alt, line }) = self.stack.pop() {
                    let link = self.links.last().cloned();
                    // An image is a block of its own: the paragraph it is in goes on after it.
                    let before = match self.stack.last_mut() {
                        Some(Frame::Inline { spans, line, .. }) => Some((std::mem::take(spans), *line)),
                        _ => None,
                    };
                    let image = Block::Image { url, alt, link, line };
                    match before {
                        Some((spans, pline)) => {
                            let spans = trim_spans(spans);
                            // Under the paragraph's frame: into its container.
                            let frame = self.stack.pop();
                            if spans.iter().any(|s| !s.text.trim().is_empty()) {
                                self.push_block(Block::Paragraph { spans, line: pline });
                            }
                            self.push_block(image);
                            if let Some(f) = frame {
                                self.stack.push(f);
                            }
                        }
                        None => self.push_block(image),
                    }
                }
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.close_implicit();
        while self.stack.len() > 1 {
            let frame = self.stack.pop();
            if let Some(Frame::Inline { spans, line, .. }) = frame {
                self.push_block(Block::Paragraph { spans, line });
            }
        }
        match self.stack.pop() {
            Some(Frame::Blocks { blocks, .. }) => blocks,
            _ => Vec::new(),
        }
    }
}

/// Join with the previous span when the style is the same.
fn push_span(spans: &mut Vec<Span>, span: Span) {
    match spans.last_mut() {
        Some(last) if last.style == span.style => last.text.push_str(&span.text),
        _ => spans.push(span),
    }
}

fn trim_spans(mut spans: Vec<Span>) -> Vec<Span> {
    if let Some(first) = spans.first_mut() {
        first.text = first.text.trim_start().to_string();
    }
    if let Some(last) = spans.last_mut() {
        last.text = last.text.trim_end().to_string();
    }
    spans.retain(|s| !s.text.is_empty());
    spans
}

/// Parse Markdown into blocks.
pub fn parse(text: &str) -> Vec<Block> {
    let line_starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let line_of = |offset: usize| line_starts.partition_point(|&s| s <= offset).saturating_sub(1);
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_GFM | Options::ENABLE_FOOTNOTES;
    let mut b = Builder { stack: vec![Frame::Blocks { blocks: Vec::new(), quote: None, task: None }], ..Default::default() };
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        let line = line_of(range.start);
        match event {
            Event::Start(tag) => b.start(tag, line),
            Event::End(end) => b.end(end),
            Event::Text(t) => {
                let style = b.style(false);
                b.inline(Span { text: t.to_string(), style }, line);
            }
            Event::Code(t) => {
                let style = b.style(true);
                b.inline(Span { text: t.to_string(), style }, line);
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                let style = b.style(true);
                b.inline(Span { text: t.to_string(), style }, line);
            }
            Event::SoftBreak => {
                let style = b.style(false);
                b.inline(Span { text: " ".into(), style }, line);
            }
            Event::HardBreak => {
                let style = b.style(false);
                b.inline(Span { text: "\n".into(), style }, line);
            }
            Event::Html(t) => match b.stack.last_mut() {
                Some(Frame::Html { text, .. }) => text.push_str(&t),
                _ => b.push_block(Block::Html { text: t.trim_end().to_string(), line }),
            },
            Event::InlineHtml(t) => {
                // <br> is a line break; other tags are left out.
                if t.trim().to_lowercase().starts_with("<br") {
                    let style = b.style(false);
                    b.inline(Span { text: "\n".into(), style }, line);
                }
            }
            Event::FootnoteReference(name) => {
                let style = b.style(false);
                b.inline(Span { text: format!("[{name}]"), style }, line);
            }
            Event::Rule => b.push_block(Block::Rule { line }),
            Event::TaskListMarker(done) => {
                for frame in b.stack.iter_mut().rev() {
                    if let Frame::Blocks { task, quote: None, .. } = frame {
                        *task = Some(done);
                        break;
                    }
                }
            }
        }
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(b: &Block) -> String {
        match b {
            Block::Heading { spans, .. } | Block::Paragraph { spans, .. } => plain(spans),
            Block::Code { text, .. } | Block::Html { text, .. } => text.clone(),
            _ => String::new(),
        }
    }

    #[test]
    fn headings_paragraphs_and_styles() {
        let md = "# Title\n\nSome **bold** and *italic* with `code` and [a link](https://x.y).\n\n## Next\n";
        let blocks = parse(md);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, line: 0, .. }));
        let Block::Paragraph { spans, line } = &blocks[1] else { panic!("{:?}", blocks[1]) };
        assert_eq!(*line, 2);
        assert_eq!(plain(spans), "Some bold and italic with code and a link.");
        assert!(spans.iter().any(|s| s.text == "bold" && s.style.bold));
        assert!(spans.iter().any(|s| s.text == "italic" && s.style.italic));
        assert!(spans.iter().any(|s| s.text == "code" && s.style.code));
        assert!(spans.iter().any(|s| s.text == "a link" && s.style.link.as_deref() == Some("https://x.y")));
        assert!(matches!(&blocks[2], Block::Heading { level: 2, line: 4, .. }));
    }

    #[test]
    fn lists_tasks_quotes_and_code() {
        let md = "- one\n- [x] done\n- [ ] todo\n  1. nested\n\n> [!WARNING]\n> Careful.\n\n```rust\nfn main() {}\n```\n\n---\n";
        let blocks = parse(md);
        let Block::List { start: None, items, line: 0 } = &blocks[0] else { panic!("{:?}", blocks[0]) };
        assert_eq!(items.len(), 3);
        assert_eq!((items[0].task, items[1].task, items[2].task), (None, Some(true), Some(false)));
        assert_eq!(text_of(&items[1].blocks[0]), "done");
        assert!(matches!(&items[2].blocks[1], Block::List { start: Some(1), .. }));
        let Block::Quote { alert, blocks: inner, .. } = &blocks[1] else { panic!("{:?}", blocks[1]) };
        assert_eq!((*alert, text_of(&inner[0])), (Some(Alert::Warning), "Careful.".to_string()));
        assert_eq!(blocks[2], Block::Code { lang: "rust".into(), text: "fn main() {}".into(), line: 8 });
        assert!(matches!(blocks[3], Block::Rule { line: 12 }));
    }

    #[test]
    fn tables_images_and_slugs() {
        let md = "| Key | Value |\n|:----|------:|\n| `a` | 1 |\n\nBefore ![logo](img/logo.png) after\n\n[![badge](https://b.svg)](https://ci)\n";
        let blocks = parse(md);
        let Block::Table { align, head, rows, .. } = &blocks[0] else { panic!("{:?}", blocks[0]) };
        assert_eq!(align, &[Align::Left, Align::Right]);
        assert_eq!((plain(&head[0]), plain(&rows[0][0]), rows[0][0][0].style.code), ("Key".to_string(), "a".to_string(), true));
        assert_eq!(text_of(&blocks[1]), "Before");
        assert_eq!(blocks[2], Block::Image { url: "img/logo.png".into(), alt: "logo".into(), link: None, line: 4 });
        assert_eq!(text_of(&blocks[3]), "after");
        assert_eq!(blocks[4], Block::Image { url: "https://b.svg".into(), alt: "badge".into(), link: Some("https://ci".into()), line: 6 });
        assert_eq!(slug("Run & Debug"), "run--debug");
        assert_eq!(slug("Graphyne 0.1 — Windows"), "graphyne-01--windows");
    }
}
