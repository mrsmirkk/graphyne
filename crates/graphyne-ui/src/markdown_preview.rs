//! Markdown preview (the eye button of a `.md` tab, Ctrl+Shift+V): the file drawn as a page
//! in the other half of the editor, updated as you type and scrolled along with the editor.
//! Links open (web pages in the browser, other files in Graphyne, `#anchors` here); images
//! of the project show, web images stay links (nothing is downloaded).

use crate::assets::Icon;
use crate::components::icon;
use crate::editor::Editor;
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontStyle, FontWeight, Hsla, InteractiveText, ScrollHandle, SharedString, StrikethroughStyle,
    StyledText, Subscription, Task, TextRun, UnderlineStyle, WeakEntity, Window, div, img, px, relative,
};
use graphyne_core::LanguageId;
use graphyne_core::markdown::{self, Alert, Align, Block, ListItem, Span};
use graphyne_syntax::HighlightKind;
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub enum PreviewEvent {
    /// A link to another file of the project.
    OpenFile(PathBuf),
}

/// Code blocks' highlighting, by the block's first line.
type CodeColors = HashMap<usize, Vec<(Range<usize>, HighlightKind)>>;

pub struct MarkdownPreview {
    pub path: PathBuf,
    /// The editor of the file (its text as you type), when it is open.
    editor: Option<WeakEntity<Editor>>,
    blocks: Arc<Vec<Block>>,
    code: Arc<CodeColors>,
    /// The editor text version the blocks are of.
    version: Option<u64>,
    loaded: bool,
    parse_task: Option<Task<()>>,
    scroll: ScrollHandle,
    /// The editor's top line last followed.
    last_top: Option<usize>,
    focus_handle: FocusHandle,
    _editor_sub: Option<Subscription>,
}

impl EventEmitter<PreviewEvent> for MarkdownPreview {}

impl Focusable for MarkdownPreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Whether the preview is for this kind of file.
pub fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|e| matches!(e.to_string_lossy().to_lowercase().as_str(), "md" | "markdown" | "mdown" | "mkd"))
}

impl MarkdownPreview {
    pub fn new(path: PathBuf, editor: Option<Entity<Editor>>, cx: &mut Context<Self>) -> Self {
        let mut p = Self {
            path,
            editor: None,
            blocks: Arc::new(Vec::new()),
            code: Arc::new(HashMap::new()),
            version: None,
            loaded: false,
            parse_task: None,
            scroll: ScrollHandle::new(),
            last_top: None,
            focus_handle: cx.focus_handle(),
            _editor_sub: None,
        };
        match editor {
            Some(e) => p.set_editor(e, cx),
            None => p.load_from_disk(cx),
        }
        p
    }

    pub fn title(&self) -> String {
        format!("Preview {}", self.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
    }

    /// Whether the text comes from an open editor (else from the file on disk).
    pub fn has_editor(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.upgrade().is_some())
    }

    /// Follow this editor: its text as you type, its scrolling.
    pub fn set_editor(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        self._editor_sub = Some(cx.observe(&editor, |this, editor, cx| this.editor_changed(editor, cx)));
        self.editor = Some(editor.downgrade());
        self.version = None;
        self.editor_changed(editor, cx);
    }

    fn editor_changed(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let (version, top, text) = {
            let e = editor.read(cx);
            let version = e.buffer.version();
            let text = (self.version != Some(version)).then(|| e.buffer.rope().to_string());
            (version, e.view_state().2.max(0.) as usize, text)
        };
        if let Some(text) = text {
            self.version = Some(version);
            // The first time at once, then once typing pauses.
            let delay = if self.loaded { Duration::from_millis(150) } else { Duration::ZERO };
            self.schedule_parse(text, delay, cx);
        }
        if self.last_top != Some(top) {
            self.last_top = Some(top);
            self.follow(top);
            cx.notify();
        }
    }

    fn load_from_disk(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let text = cx.background_spawn(async move { std::fs::read_to_string(&path).unwrap_or_default() }).await;
            this.update(cx, |this, cx| this.schedule_parse(text, Duration::ZERO, cx)).ok();
        })
        .detach();
    }

    fn schedule_parse(&mut self, text: String, delay: Duration, cx: &mut Context<Self>) {
        self.parse_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let (blocks, code) = cx
                .background_spawn(async move {
                    let blocks = markdown::parse(&text);
                    let mut code = HashMap::new();
                    highlight_code(&blocks, &mut code);
                    (blocks, code)
                })
                .await;
            this.update(cx, |this, cx| {
                this.blocks = Arc::new(blocks);
                this.code = Arc::new(code);
                this.loaded = true;
                if let Some(top) = this.last_top {
                    this.follow(top);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Scroll to the block at the editor's top line.
    fn follow(&self, top: usize) {
        let ix = self.blocks.iter().rposition(|b| b.line() <= top).unwrap_or(0);
        self.scroll.scroll_to_top_of_item(ix);
    }

    /// A clicked link: a web page in the browser, a heading of this page, another file of the
    /// project in Graphyne.
    fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let url = url.trim();
        if let Some(anchor) = url.strip_prefix('#') {
            let wanted = percent_decode(anchor).to_lowercase();
            if let Some(ix) = self.blocks.iter().position(|b| matches!(b, Block::Heading { spans, .. } if markdown::slug(&markdown::plain(spans)) == wanted)) {
                self.scroll.scroll_to_top_of_item(ix);
                cx.notify();
            }
            return;
        }
        if url.contains("://") || url.starts_with("mailto:") {
            cx.open_url(url);
            return;
        }
        let file = url.split(['#', '?']).next().unwrap_or(url);
        let path = self.path.parent().unwrap_or(Path::new(".")).join(percent_decode(file));
        if path.exists() {
            cx.emit(PreviewEvent::OpenFile(path));
        }
    }
}

/// "My%20File.md" → "My File.md".
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The language of a code fence's word ("rust", "py", "bash").
fn fence_language(word: &str) -> Option<LanguageId> {
    let w = word.trim().to_lowercase();
    let ext = match w.as_str() {
        "" => return None,
        "rust" => "rs",
        "python" | "python3" | "py3" => "py",
        "javascript" | "node" | "mjs" => "js",
        "typescript" => "ts",
        "shell" | "bash" | "sh" | "zsh" | "console" | "shellsession" => "sh",
        "golang" => "go",
        "csharp" | "c#" => "cs",
        "c++" | "cxx" => "cpp",
        "kotlin" => "kt",
        "ruby" => "rb",
        "yml" => "yaml",
        "jsonc" | "json5" => "json",
        "postgresql" | "mysql" | "sqlite" => "sql",
        other => other,
    };
    let id = LanguageId::from_path(Path::new(&format!("x.{ext}")));
    (id != LanguageId::PlainText && graphyne_syntax::supports(id)).then_some(id)
}

fn highlight_code(blocks: &[Block], out: &mut CodeColors) {
    for b in blocks {
        match b {
            Block::Code { lang, text, line } if text.len() < 200_000 => {
                let Some(id) = fence_language(lang) else { continue };
                let rope = ropey::Rope::from_str(text);
                if let Some(tree) = graphyne_syntax::parse(id, &rope, None) {
                    let spans = graphyne_syntax::highlight(id, &tree, &rope, 0..text.len());
                    out.insert(*line, spans.into_iter().map(|s| (s.range, s.kind)).collect());
                }
            }
            Block::Quote { blocks, .. } => highlight_code(blocks, out),
            Block::List { items, .. } => {
                for item in items {
                    highlight_code(&item.blocks, out);
                }
            }
            _ => {}
        }
    }
}

/// What drawing the blocks needs.
struct Draw {
    base: gpui::Font,
    code_font: gpui::Font,
    dir: PathBuf,
    entity: WeakEntity<MarkdownPreview>,
    code: Arc<CodeColors>,
    /// Ids for the clickable texts.
    next_id: Cell<usize>,
}

const BODY: f32 = 14.;

impl Draw {
    fn id(&self) -> usize {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    /// Text of styled spans; links are clickable.
    fn rich(&self, spans: &[Span], bold: bool, tint: Hsla) -> gpui::AnyElement {
        let mut text = String::new();
        let mut runs = Vec::new();
        let mut links: Vec<(Range<usize>, String)> = Vec::new();
        for s in spans {
            if s.text.is_empty() {
                continue;
            }
            let start = text.len();
            text.push_str(&s.text);
            let mut font = if s.style.code { self.code_font.clone() } else { self.base.clone() };
            if s.style.bold || bold {
                font.weight = FontWeight::BOLD;
            }
            if s.style.italic {
                font.style = FontStyle::Italic;
            }
            let link = s.style.link.is_some();
            let fg = if link { color(c::ACCENT) } else { tint };
            runs.push(TextRun {
                len: s.text.len(),
                font,
                color: fg,
                background_color: s.style.code.then(|| color_a(c::TEXT, 0.09)),
                underline: link.then(|| UnderlineStyle { thickness: px(1.), color: Some(color_a(c::ACCENT, 0.55)), wavy: false }),
                strikethrough: s.style.strike.then(|| StrikethroughStyle { thickness: px(1.), color: Some(tint) }),
            });
            if let Some(url) = &s.style.link {
                links.push((start..text.len(), url.clone()));
            }
        }
        let styled = StyledText::new(text).with_runs(runs);
        if links.is_empty() {
            return div().child(styled).into_any_element();
        }
        let ranges: Vec<Range<usize>> = links.iter().map(|(r, _)| r.clone()).collect();
        let urls: Vec<String> = links.into_iter().map(|(_, u)| u).collect();
        let entity = self.entity.clone();
        InteractiveText::new(("md-text", self.id()), styled)
            .on_click(ranges, move |ix, _, cx| {
                if let Some(url) = urls.get(ix) {
                    let url = url.clone();
                    entity.update(cx, |p, cx| p.open_link(&url, cx)).ok();
                }
            })
            .into_any_element()
    }

    fn blocks(&self, blocks: &[Block], tight: bool) -> Vec<gpui::AnyElement> {
        blocks.iter().map(|b| self.block(b, tight)).collect()
    }

    fn block(&self, block: &Block, tight: bool) -> gpui::AnyElement {
        let gap = if tight { 4. } else { 12. };
        match block {
            Block::Heading { level, spans, line } => {
                let size = [26., 21., 17.5, 15.5, 14., 13.][(*level as usize).clamp(1, 6) - 1];
                div()
                    .when(*line > 0, |d| d.mt(px(if *level <= 2 { 22. } else { 16. })))
                    .mb(px(10.))
                    .text_size(px(size))
                    .line_height(relative(1.3))
                    .when(*level <= 2, |d| d.pb(px(6.)).border_b_1().border_color(color(c::BORDER)))
                    .child(self.rich(spans, true, color(c::TEXT)))
                    .into_any_element()
            }
            Block::Paragraph { spans, .. } => div().mb(px(gap)).child(self.rich(spans, false, color(c::TEXT))).into_any_element(),
            Block::Code { lang, text, line } => {
                let mut runs = Vec::new();
                let colors = self.code.get(line);
                let mut pos = 0;
                let plain_run = |len: usize| TextRun { len, font: self.code_font.clone(), color: color(c::TEXT), background_color: None, underline: None, strikethrough: None };
                for (range, kind) in colors.into_iter().flatten() {
                    let (start, end) = (range.start.max(pos).min(text.len()), range.end.min(text.len()));
                    if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                        continue;
                    }
                    if start > pos {
                        runs.push(plain_run(start - pos));
                    }
                    let mut font = self.code_font.clone();
                    if theme::is_italic(*kind) {
                        font.style = FontStyle::Italic;
                    }
                    runs.push(TextRun { len: end - start, font, color: theme::syntax(*kind), background_color: None, underline: None, strikethrough: None });
                    pos = end;
                }
                if pos < text.len() {
                    runs.push(plain_run(text.len() - pos));
                }
                let code: SharedString = if text.is_empty() { " ".into() } else { text.clone().into() };
                if text.is_empty() {
                    runs = vec![plain_run(1)];
                }
                div()
                    .id(("md-code", self.id()))
                    .relative()
                    .mb(px(gap.max(10.)))
                    .p(px(12.))
                    .rounded(px(6.))
                    .bg(color(c::CANVAS))
                    .border_1()
                    .border_color(color(c::BORDER))
                    .overflow_x_scroll()
                    .text_size(px(theme::code_size() - 0.5))
                    .line_height(relative(1.45))
                    .whitespace_nowrap()
                    .child(StyledText::new(code).with_runs(runs))
                    .when(!lang.is_empty(), |d| {
                        d.child(div().absolute().top(px(4.)).right(px(8.)).text_size(px(10.5)).text_color(color(c::TEXT_FAINT)).font_family(theme::fonts().ui).child(lang.clone()))
                    })
                    .into_any_element()
            }
            Block::Quote { alert, blocks, .. } => {
                let (tint, title, ic) = match alert {
                    Some(Alert::Note) => (c::BLUE, "Note", Icon::Bell),
                    Some(Alert::Tip) => (c::GREEN, "Tip", Icon::Sparkle),
                    Some(Alert::Important) => (0xB07FE0, "Important", Icon::Bolt),
                    Some(Alert::Warning) => (c::YELLOW, "Warning", Icon::Warning),
                    Some(Alert::Caution) => (c::RED, "Caution", Icon::Error),
                    None => (c::TEXT_FAINT, "", Icon::Dot),
                };
                div()
                    .mb(px(gap.max(10.)))
                    .pl(px(14.))
                    .py(px(2.))
                    .border_l(px(3.))
                    .border_color(color(tint))
                    .text_color(color(c::TEXT_MUTED))
                    .when(alert.is_some(), |d| {
                        d.child(div().flex().items_center().gap(px(6.)).mb(px(6.)).text_color(color(tint)).font_weight(FontWeight::SEMIBOLD).child(icon(ic, 14., color(tint))).child(title))
                    })
                    .children(self.blocks(blocks, true))
                    .into_any_element()
            }
            Block::List { start, items, .. } => div()
                .mb(px(if tight { 2. } else { 12. }))
                .flex()
                .flex_col()
                .gap(px(3.))
                .children(items.iter().enumerate().map(|(n, item)| self.item(*start, n, item)))
                .into_any_element(),
            Block::Table { align, head, rows, .. } => {
                let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
                let cell = |spans: Option<&Vec<Span>>, col: usize, header: bool| {
                    let a = align.get(col).copied().unwrap_or(Align::None);
                    div()
                        .flex_1()
                        .min_w(px(60.))
                        .px(px(10.))
                        .py(px(6.))
                        .when(col > 0, |d| d.border_l_1().border_color(color(c::BORDER)))
                        .when(a == Align::Center, |d| d.text_center())
                        .when(a == Align::Right, |d| d.text_right())
                        .child(self.rich(spans.map(Vec::as_slice).unwrap_or(&[]), header, color(c::TEXT)))
                };
                let row = |cells: &Vec<Vec<Span>>, header: bool, odd: bool| {
                    div()
                        .flex()
                        .w_full()
                        .when(header, |d| d.bg(color(c::HOVER)))
                        .when(!header && odd, |d| d.bg(color_a(c::TEXT, 0.025)))
                        .border_t_1()
                        .border_color(color(c::BORDER))
                        .children((0..cols).map(|col| cell(cells.get(col), col, header)))
                };
                div()
                    .mb(px(14.))
                    .w_full()
                    .flex()
                    .flex_col()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(c::BORDER))
                    .overflow_hidden()
                    .child(row(head, true, false).border_t_0())
                    .children(rows.iter().enumerate().map(|(i, r)| row(r, false, i % 2 == 1)))
                    .into_any_element()
            }
            Block::Rule { .. } => div().my(px(18.)).h(px(1.)).bg(color(c::BORDER)).into_any_element(),
            Block::Image { url, alt, link, .. } => self.image(url, alt, link.as_deref(), gap),
            Block::Html { text, .. } => div()
                .mb(px(gap))
                .font_family(theme::fonts().code)
                .text_size(px(12.))
                .text_color(color(c::TEXT_DIM))
                .child(text.clone())
                .into_any_element(),
        }
    }

    fn item(&self, start: Option<u64>, n: usize, item: &ListItem) -> gpui::AnyElement {
        let marker: gpui::AnyElement = match (item.task, start) {
            (Some(done), _) => div()
                .mt(px(4.))
                .size(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .border_1()
                .border_color(if done { color(c::ACCENT) } else { color(c::TEXT_FAINT) })
                .when(done, |d| d.bg(color(c::ACCENT)).child(icon(Icon::Check, 10., color(0xFFFFFF))))
                .into_any_element(),
            (None, Some(first)) => div().text_color(color(c::TEXT_MUTED)).child(format!("{}.", first + n as u64)).into_any_element(),
            (None, None) => div().text_color(color(c::TEXT_MUTED)).child("•").into_any_element(),
        };
        div()
            .flex()
            .gap(px(6.))
            .child(div().flex_none().w(px(22.)).flex().justify_end().pr(px(2.)).child(marker))
            .child(div().flex_1().min_w(px(0.)).flex().flex_col().children(self.blocks(&item.blocks, true)))
            .into_any_element()
    }

    /// A picture of the project; a web picture stays a link (nothing is downloaded).
    fn image(&self, url: &str, alt: &str, link: Option<&str>, gap: f32) -> gpui::AnyElement {
        let web = url.contains("://");
        let local = (!web).then(|| self.dir.join(percent_decode(url.split(['?', '#']).next().unwrap_or(url)))).filter(|p| p.is_file());
        let target = link.map(str::to_string).or_else(|| web.then(|| url.to_string()));
        let entity = self.entity.clone();
        let clickable = move |d: gpui::Stateful<gpui::Div>| match target.clone() {
            Some(t) => d.cursor_pointer().on_click(move |_, _, cx| {
                let t = t.clone();
                entity.update(cx, |p, cx| p.open_link(&t, cx)).ok();
            }),
            None => d,
        };
        let id = ("md-image", self.id());
        match local {
            Some(path) => clickable(div().id(id).mb(px(gap)).max_w_full()).child(img(path).max_w_full()).into_any_element(),
            None => {
                let label = if alt.is_empty() { url.to_string() } else { alt.to_string() };
                // In a row: as wide as its text, not the page.
                let chip = clickable(
                    div()
                        .id(id)
                        .mb(px(gap))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(3.))
                        .w_auto()
                        .max_w_full()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(color(c::BORDER))
                        .text_size(px(12.5))
                        .text_color(color(c::TEXT_MUTED)),
                )
                .child(icon(Icon::File, 12., color(c::TEXT_DIM)))
                .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().child(if web { format!("{label} (web image)") } else { format!("{label} (not found: {url})") }));
                div().flex().child(chip).into_any_element()
            }
        }
    }
}

impl Render for MarkdownPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = Draw {
            base: gpui::font(theme::fonts().ui),
            code_font: gpui::font(theme::fonts().code),
            dir: self.path.parent().map(Path::to_path_buf).unwrap_or_default(),
            entity: cx.entity().downgrade(),
            code: self.code.clone(),
            next_id: Cell::new(0),
        };
        let blocks = self.blocks.clone();
        let empty = self.loaded && blocks.is_empty();
        div()
            .id("md-preview")
            .key_context("MarkdownPreview")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(color(c::ISLAND))
            .font_family(theme::fonts().ui)
            .text_size(px(BODY))
            .line_height(relative(1.55))
            .text_color(color(c::TEXT))
            .child(
                div()
                    .id("md-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pt(px(22.))
                    .pb(px(60.))
                    // One child per top-level block: the preview scrolls to them by index.
                    .children(blocks.iter().map(|b| div().w_full().flex().justify_center().child(div().w_full().max_w(px(860.)).px(px(32.)).child(draw.block(b, false)))))
                    .when(empty, |d| d.child(div().px(px(32.)).text_color(color(c::TEXT_DIM)).child("Nothing to show: the file is empty"))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_and_links() {
        assert_eq!(fence_language("rust"), Some(LanguageId::Rust));
        assert_eq!(fence_language("Python"), Some(LanguageId::Python));
        assert_eq!(fence_language("bash").is_some(), graphyne_syntax::supports(LanguageId::from_path(Path::new("x.sh"))));
        assert_eq!(fence_language("no-such-language"), None);
        assert_eq!(fence_language(""), None);
        assert_eq!(percent_decode("My%20File.md"), "My File.md");
        assert_eq!(percent_decode("100%"), "100%");
        assert!(is_markdown(Path::new("README.md")) && is_markdown(Path::new("a.Markdown")) && !is_markdown(Path::new("a.txt")));
    }
}
