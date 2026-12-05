//! HTTP client (bottom panel): the answers to the requests of `.http` / `.rest` files, newest
//! first, and the environment their `{{variables}}` come from. The requests are sent by
//! [`graphyne_core::http_client`] (the system's curl) in the background.

use crate::assets::Icon;
use crate::components::{icon, island, island_header, small_icon_button, tooltip};
use crate::editor::Editor;
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{AnyElement, ClipboardItem, Context, Entity, EventEmitter, MouseButton, Pixels, Point, SharedString, Window, anchored, deferred, div, point, px, uniform_list};
use graphyne_core::http_client::{self as http, BodyKind, Environments, Prepared, Response, Variables};
use graphyne_core::{Buffer, LanguageId};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Answers kept (the oldest go).
const MAX_ENTRIES: usize = 100;
const LIST_W: f32 = 290.;

pub enum HttpEvent {
    ShowTerminal,
    /// Go to (path, 0-based line).
    OpenAt(PathBuf, usize),
    Notify(String, bool),
}

enum State {
    /// The flag stops it.
    Sending(Arc<AtomicBool>, Instant),
    Done(Response),
    Failed(String),
    /// Stopped before the answer came.
    Stopped,
}

struct Entry {
    id: u64,
    /// `### Name` / `# @name`.
    name: Option<String>,
    method: String,
    /// Filled in (as written when filling in failed).
    url: String,
    path: PathBuf,
    line: usize,
    environment: Option<String>,
    request: Option<Prepared>,
    state: State,
}

impl Entry {
    fn label(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => self.url.split_once("://").map(|(_, rest)| rest).unwrap_or(&self.url).to_string(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Body,
    Headers,
    Request,
}

pub struct HttpPanel {
    root: PathBuf,
    entries: Vec<Entry>,
    selected: Option<u64>,
    tab: Tab,
    /// The selected answer's body (or headers, or the request sent), highlighted.
    view: Entity<Editor>,
    /// What the view shows: (entry, tab, whether the answer had come).
    shown: Option<(u64, Tab, bool)>,
    /// The environment of `http-client.env.json` the variables come from.
    pub environment: Option<String>,
    environments: Environments,
    /// Where the environment files are looked for: the folder of the last request's file.
    last_dir: PathBuf,
    env_menu: Option<Point<Pixels>>,
    next_id: u64,
}

impl EventEmitter<HttpEvent> for HttpPanel {}

fn method_color(method: &str) -> u32 {
    match method {
        "GET" => c::GREEN,
        "POST" => c::YELLOW,
        "PUT" | "PATCH" => c::BLUE,
        "DELETE" => c::RED,
        _ => c::TEXT_MUTED,
    }
}

fn status_color(status: u16) -> u32 {
    match status {
        200..300 => c::GREEN,
        300..400 => c::BLUE,
        400..500 => c::ORANGE,
        _ => c::RED,
    }
}

/// "▸ name" chip of a method, fixed width so the names line up.
fn method_badge(method: &str) -> gpui::Div {
    let tint = color(method_color(method));
    div()
        .flex_none()
        .w(px(50.))
        .text_size(px(10.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .font_family(theme::fonts().code)
        .text_color(tint)
        .child(method.to_string())
}

impl HttpPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|cx| Editor::new(None, Buffer::new(), root.clone(), None, None, cx));
        let environments = Environments::find(&root, &root);
        Self { last_dir: root.clone(), root, entries: Vec::new(), selected: None, tab: Tab::Body, view, shown: None, environment: None, environments, env_menu: None, next_id: 0 }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Send the request of `text` (a `.http` file's) that has `line` in it.
    pub fn run(&mut self, path: PathBuf, line: usize, text: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let file = http::parse(text);
        let Some(request) = file.at_line(line).cloned() else {
            return Err("No HTTP request here: write one like GET https://example.com".into());
        };
        let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.root.clone());
        self.environments = Environments::find(&dir, &self.root);
        self.last_dir = dir.clone();
        // One environment: nothing to choose.
        if self.environment.is_none() && self.environments.names.len() == 1 {
            self.environment = self.environments.names.first().cloned();
        }
        let vars = Variables { file: &file.variables, environments: &self.environments, environment: self.environment.as_deref() };
        let id = self.next_id;
        self.next_id += 1;
        let mut entry = Entry { id, name: request.name.clone(), method: request.method.clone(), url: request.url.clone(), path, line: request.line, environment: self.environment.clone(), request: None, state: State::Failed(String::new()) };
        match http::prepare(&request, &vars, &dir) {
            Err(e) => entry.state = State::Failed(e),
            Ok(prepared) => {
                entry.url = prepared.url.clone();
                entry.request = Some(prepared.clone());
                entry.state = self.send(id, prepared, cx);
            }
        }
        self.push(entry, cx);
        Ok(())
    }

    fn send(&mut self, id: u64, prepared: Prepared, cx: &mut Context<Self>) -> State {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { http::send(&prepared, &flag) }).await;
            this.update(cx, |this, cx| this.finish(id, result, cx)).ok();
        })
        .detach();
        // The seconds shown while it's on its way.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let sending = this.update(cx, |this, cx| {
                    cx.notify();
                    this.entries.iter().any(|e| e.id == id && matches!(e.state, State::Sending(..)))
                });
                if !matches!(sending, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        State::Sending(cancel, Instant::now())
    }

    fn push(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let id = entry.id;
        self.entries.insert(0, entry);
        self.entries.truncate(MAX_ENTRIES);
        self.select(id, cx);
    }

    /// The same request again, as it was filled in.
    fn resend(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(old) = self.entries.iter().find(|e| e.id == id) else { return };
        let Some(prepared) = old.request.clone() else { return };
        let new_id = self.next_id;
        self.next_id += 1;
        let mut entry = Entry { id: new_id, name: old.name.clone(), method: old.method.clone(), url: old.url.clone(), path: old.path.clone(), line: old.line, environment: old.environment.clone(), request: Some(prepared.clone()), state: State::Failed(String::new()) };
        entry.state = self.send(new_id, prepared, cx);
        self.push(entry, cx);
    }

    fn finish(&mut self, id: u64, result: Result<Response, String>, cx: &mut Context<Self>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            let stopped = matches!(&e.state, State::Sending(flag, _) if flag.load(Ordering::Relaxed));
            e.state = match result {
                Ok(r) => State::Done(r),
                Err(_) if stopped => State::Stopped,
                Err(m) => State::Failed(m),
            };
        }
        self.sync_view(cx);
        cx.notify();
    }

    fn cancel(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(Entry { state: State::Sending(flag, _), .. }) = self.entries.iter().find(|e| e.id == id) {
            flag.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn select(&mut self, id: u64, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.sync_view(cx);
        cx.notify();
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.sync_view(cx);
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        for e in &self.entries {
            if let State::Sending(flag, _) = &e.state {
                flag.store(true, Ordering::Relaxed);
            }
        }
        self.entries.clear();
        self.selected = None;
        self.shown = None;
        self.view.update(cx, |v, cx| v.show_text("", LanguageId::PlainText, cx));
        cx.notify();
    }

    /// Put the selected answer's body / headers / request in the view.
    fn sync_view(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.selected.and_then(|id| self.entries.iter().find(|e| e.id == id)) else { return };
        let done = matches!(entry.state, State::Done(_));
        let key = (entry.id, self.tab, done);
        if self.shown == Some(key) {
            return;
        }
        let (text, language) = match (self.tab, &entry.state, &entry.request) {
            (Tab::Body, State::Done(r), _) => {
                let lang = match r.kind() {
                    BodyKind::Json => LanguageId::Json,
                    BodyKind::Html | BodyKind::Xml => LanguageId::Html,
                    _ => LanguageId::PlainText,
                };
                (r.display_body(), lang)
            }
            (Tab::Headers, State::Done(r), _) => {
                let mut t = format!("{} {} {}", r.version, r.status, r.reason).trim().to_string();
                for (k, v) in &r.headers {
                    t.push_str(&format!("\n{k}: {v}"));
                }
                (t, LanguageId::PlainText)
            }
            (Tab::Request, _, Some(p)) => {
                let mut t = format!("{} {}", p.method, p.url);
                for (k, v) in &p.headers {
                    t.push_str(&format!("\n{k}: {v}"));
                }
                if let Some(b) = &p.body {
                    t.push_str("\n\n");
                    t.push_str(&String::from_utf8_lossy(b));
                }
                (t, LanguageId::PlainText)
            }
            _ => (String::new(), LanguageId::PlainText),
        };
        self.shown = Some(key);
        self.view.update(cx, |v, cx| v.show_text(&text, language, cx));
    }

    fn copy(&self, text: String, what: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(HttpEvent::Notify(format!("Copied {what}"), false));
    }

    /// Open `http-client.env.json`, or make one with an example environment.
    fn open_env_file(&mut self, cx: &mut Context<Self>) {
        let dir = self.environments.dir.clone().unwrap_or_else(|| self.root.clone());
        let file = dir.join(http::ENV_FILE);
        if !file.exists() {
            let example = "{\n  \"dev\": {\n    \"host\": \"http://localhost:8080\"\n  },\n  \"prod\": {\n    \"host\": \"https://example.com\"\n  }\n}\n";
            if let Err(e) = std::fs::write(&file, example) {
                cx.emit(HttpEvent::Notify(format!("Couldn't write {}: {e}", file.display()), true));
                return;
            }
            self.environments = Environments::read(&dir);
        }
        cx.emit(HttpEvent::OpenAt(file, 0));
    }

    fn render_env_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let anchor = self.env_menu?;
        let entity = cx.entity();
        let row = |id: SharedString, label: String, checked: bool, choice: Option<Option<String>>| {
            let entity = entity.clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .child(div().w(px(14.)).flex_none().when(checked, |d| d.child(icon(Icon::Check, 13., color(c::ACCENT)))))
                .child(div().flex_1().whitespace_nowrap().child(label))
                .on_click(move |_, _, cx| {
                    let choice = choice.clone();
                    entity.update(cx, |this, cx| {
                        this.env_menu = None;
                        match choice {
                            Some(env) => this.environment = env,
                            None => this.open_env_file(cx),
                        }
                        cx.notify();
                    })
                })
        };
        let mut menu = div()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.env_menu = None;
                cx.notify();
            }))
            .p(px(4.))
            .min_w(px(220.))
            .flex()
            .flex_col()
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .rounded(px(8.))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .text_color(color(c::TEXT))
            .child(row("http-env-none".into(), "No environment".into(), self.environment.is_none(), Some(None)));
        for (ix, name) in self.environments.names.iter().enumerate() {
            menu = menu.child(row(format!("http-env-{ix}").into(), name.clone(), self.environment.as_deref() == Some(name), Some(Some(name.clone()))));
        }
        // Chosen before, but not in the files found now.
        if let Some(env) = self.environment.as_ref().filter(|e| !self.environments.names.contains(e)) {
            menu = menu.child(row("http-env-gone".into(), format!("{env} (not in {})", http::ENV_FILE), true, Some(Some(env.clone()))));
        }
        let exists = self.environments.dir.as_ref().is_some_and(|d| d.join(http::ENV_FILE).exists());
        let label = if exists { format!("Open {}", http::ENV_FILE) } else { format!("Create {}", http::ENV_FILE) };
        menu = menu.child(div().h(px(1.)).my(px(4.)).bg(color(c::BORDER))).child(row("http-env-file".into(), label, false, None));
        Some(deferred(anchored().position(anchor + point(px(0.), px(4.))).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(2).into_any_element())
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows: Arc<Vec<(u64, String, String, Option<(u16, u32)>, bool, bool)>> = Arc::new(
            self.entries
                .iter()
                .map(|e| {
                    let (status, failed, sending) = match &e.state {
                        State::Done(r) => (Some((r.status, status_color(r.status))), false, false),
                        State::Failed(_) => (None, true, false),
                        State::Sending(..) => (None, false, true),
                        State::Stopped => (None, false, false),
                    };
                    (e.id, e.method.clone(), e.label(), status, failed, sending)
                })
                .collect(),
        );
        let selected = self.selected;
        let entity = cx.entity();
        uniform_list("http-entries", rows.len(), move |range: std::ops::Range<usize>, _, _| {
            range
                .map(|ix| {
                    let (id, method, label, status, failed, sending) = rows[ix].clone();
                    let entity = entity.clone();
                    let tail: AnyElement = match (status, failed, sending) {
                        (Some((code, tint)), _, _) => div().flex_none().text_size(px(11.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(color(tint)).child(code.to_string()).into_any_element(),
                        (_, true, _) => icon(Icon::Error, 13., color(c::RED)).into_any_element(),
                        (_, _, false) => icon(Icon::Stop, 12., color(c::TEXT_DIM)).into_any_element(),
                        _ => div().flex_none().text_size(px(11.)).text_color(color(c::TEXT_DIM)).child("…").into_any_element(),
                    };
                    div()
                        .id(("http-entry", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(24.))
                        .px(px(8.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .when(selected == Some(id), |d| d.bg(color(c::SELECTION_INACTIVE)))
                        .when(selected != Some(id), |d| d.hover(|s| s.bg(color(c::HOVER))))
                        .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.select(id, cx)))
                        .child(method_badge(&method))
                        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(12.5)).text_color(color(c::TEXT)).child(label))
                        .child(tail)
                        .into_any_element()
                })
                .collect()
        })
        .flex_1()
        .p(px(4.))
        .into_any_element()
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.selected.and_then(|id| self.entries.iter().find(|e| e.id == id)) else {
            return div().into_any_element();
        };
        let id = entry.id;
        let dim = |t: String| div().flex_none().whitespace_nowrap().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(t);
        let mut top = div().flex().flex_none().items_center().gap(px(8.)).h(px(32.)).px(px(10.)).border_b_1().border_color(color(c::BORDER));
        match &entry.state {
            State::Done(r) => {
                let tint = color(status_color(r.status));
                top = top
                    .child(div().flex_none().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(gpui::Hsla { a: 0.15, ..tint }).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(tint).child(format!("{} {}", r.status, r.reason).trim().to_string()))
                    .child(dim(format!("{} ms", r.millis)))
                    .child(dim(http::human_size(r.body.len() as u64)))
                    .when(r.redirects > 0, |d| d.child(dim(format!("{} redirect{}", r.redirects, if r.redirects == 1 { "" } else { "s" }))));
            }
            State::Failed(_) => {
                top = top.child(icon(Icon::Error, 14., color(c::RED))).child(div().flex_none().text_size(px(12.)).text_color(color(c::RED)).child(if entry.request.is_some() { "Failed" } else { "Not sent" }));
            }
            State::Stopped => {
                top = top.child(icon(Icon::Stop, 13., color(c::TEXT_DIM))).child(div().flex_none().text_size(px(12.)).text_color(color(c::TEXT_MUTED)).child("Stopped"));
            }
            State::Sending(_, since) => {
                top = top.child(div().flex_none().text_size(px(12.)).text_color(color(c::TEXT_MUTED)).child(format!("Sending… ({:.0} s)", since.elapsed().as_secs_f32().floor())));
            }
        }
        let url: SharedString = entry.url.clone().into();
        top = top
            .child(method_badge(&entry.method).w_auto())
            .child(div().id("http-url").flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(12.)).text_color(color(c::TEXT_MUTED)).tooltip(tooltip(url.clone(), None)).child(url))
            .when_some(entry.environment.clone(), |d, env| d.child(dim(format!("env: {env}"))));
        let (path, line) = (entry.path.clone(), entry.line);
        top = top.child(
            small_icon_button("http-goto", Icon::File, color(c::TEXT_MUTED))
                .tooltip(tooltip("Go to the request", None))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(HttpEvent::OpenAt(path.clone(), line)))),
        );
        if let Some(p) = &entry.request {
            let curl = p.to_curl();
            top = top.child(small_icon_button("http-curl", Icon::Copy, color(c::TEXT_MUTED)).tooltip(tooltip("Copy as a curl command", None)).on_click(cx.listener(move |this, _, _, cx| this.copy(curl.clone(), "as a curl command", cx))));
        }
        match &entry.state {
            State::Sending(..) => {
                top = top.child(small_icon_button("http-cancel", Icon::Stop, color(c::RED)).tooltip(tooltip("Stop", None)).on_click(cx.listener(move |this, _, _, cx| this.cancel(id, cx))));
            }
            _ if entry.request.is_some() => {
                top = top.child(
                    small_icon_button("http-resend", Icon::Restart, color(c::GREEN))
                        .tooltip(tooltip("Send again (the same request; ▶ in the file takes your edits)", None))
                        .on_click(cx.listener(move |this, _, _, cx| this.resend(id, cx))),
                );
            }
            _ => {}
        }

        let tab = |tid: &'static str, label: String, t: Tab, active: bool| {
            div()
                .id(tid)
                .flex_none()
                .h(px(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_size(px(12.5))
                .cursor_pointer()
                .when(active, |d| d.bg(color(c::TAB_ACTIVE)).text_color(color(c::TEXT)))
                .when(!active, |d| d.text_color(color(c::TEXT_MUTED)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_tab(t, cx)))
        };
        let content: AnyElement = match (&entry.state, self.tab) {
            (State::Failed(msg), Tab::Body | Tab::Headers) => div()
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_color(color(c::RED)).child(msg.clone()))
                .when(entry.request.is_none(), |d| d.child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child("Fix the request in the file, then ▶ or Ctrl+Enter on it again.")))
                .into_any_element(),
            (State::Sending(..), Tab::Body | Tab::Headers) => div().p(px(14.)).text_color(color(c::TEXT_DIM)).child("Waiting for the answer…").into_any_element(),
            (State::Stopped, Tab::Body | Tab::Headers) => div().p(px(14.)).text_color(color(c::TEXT_DIM)).child("Stopped before the answer came.").into_any_element(),
            (_, Tab::Request) if entry.request.is_none() => div().p(px(14.)).text_color(color(c::TEXT_DIM)).child("It wasn't sent.").into_any_element(),
            _ => div().flex_1().min_h(px(0.)).child(self.view.clone()).into_any_element(),
        };
        let mut tabs = div().flex().flex_none().items_center().gap(px(2.)).h(px(30.)).px(px(6.));
        let mut copy_body = None;
        if let State::Done(r) = &entry.state {
            tabs = tabs.child(tab("http-tab-body", "Body".into(), Tab::Body, self.tab == Tab::Body)).child(tab("http-tab-headers", format!("Headers {}", r.headers.len()), Tab::Headers, self.tab == Tab::Headers));
            if r.kind() != BodyKind::Binary && !r.body.is_empty() {
                copy_body = Some(String::from_utf8_lossy(&r.body).into_owned());
            }
        } else {
            tabs = tabs.child(tab("http-tab-body", "Answer".into(), Tab::Body, self.tab != Tab::Request));
        }
        tabs = tabs.child(tab("http-tab-request", "Request".into(), Tab::Request, self.tab == Tab::Request)).child(div().flex_1());
        if let Some(body) = copy_body {
            tabs = tabs.child(
                div()
                    .id("http-copy-body")
                    .flex_none()
                    .h(px(22.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_size(px(theme::UI_SMALL))
                    .text_color(color(c::TEXT_MUTED))
                    .hover(|s| s.bg(color(c::HOVER)))
                    .child(icon(Icon::Copy, 12., color(c::TEXT_MUTED)))
                    .child("Copy Body")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy(body.clone(), "the body", cx))),
            );
        }
        div().flex().flex_col().flex_1().min_w(px(0.)).h_full().child(top).child(tabs).child(content).into_any_element()
    }
}

impl gpui::Render for HttpPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let env_label = match &self.environment {
            Some(e) => format!("Environment: {e}"),
            None => "No environment".to_string(),
        };
        let header = island_header()
            .child(
                div()
                    .id("http-terminal-tab")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(theme::UI_TEXT))
                    .text_color(color(c::TEXT_MUTED))
                    .hover(|s| s.bg(color(c::HOVER)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(HttpEvent::ShowTerminal)))
                    .child(icon(Icon::Terminal, 13., color(c::TEXT_MUTED)))
                    .child("Terminal"),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(c::TAB_FOCUSED_BORDER))
                    .bg(color(c::TAB_FOCUSED))
                    .text_size(px(theme::UI_TEXT))
                    .text_color(color(c::TEXT))
                    .child(icon(Icon::Globe, 13., color(c::TEXT)))
                    .child(format!("HTTP Client {}", self.entries.len())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("http-env")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_size(px(theme::UI_SMALL))
                    .text_color(if self.environment.is_some() { color(c::TEXT) } else { color(c::TEXT_MUTED) })
                    .hover(|s| s.bg(color(c::HOVER)))
                    .when(self.env_menu.is_none(), |d| d.tooltip(tooltip(format!("Where {{{{variables}}}} come from: {} next to the .http file or in a folder above it", http::ENV_FILE), None)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.env_menu.is_some() {
                            this.env_menu = None;
                        } else {
                            this.environments = Environments::find(&this.last_dir, &this.root);
                            this.env_menu = Some(window.mouse_position());
                        }
                        cx.notify();
                    }))
                    .child(env_label)
                    .child(icon(Icon::ChevronDown, 11., color(c::TEXT_MUTED))),
            )
            .when(!self.entries.is_empty(), |d| d.child(small_icon_button("http-clear", Icon::Trash, color(c::TEXT_MUTED)).tooltip(tooltip("Clear the list", None)).on_click(cx.listener(|this, _, _, cx| this.clear(cx)))));
        let body: AnyElement = if self.entries.is_empty() {
            let code = |t: &'static str| div().font_family(theme::fonts().code).text_size(px(12.)).text_color(color(c::TEXT_MUTED)).child(t);
            div()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_color(color(c::TEXT_DIM))
                .child("Write requests in a .http or .rest file, then ▶ next to one or Ctrl+Enter on it:")
                .child(div().h(px(4.)))
                .child(code("### Users"))
                .child(code("GET {{host}}/users"))
                .child(code("Accept: application/json"))
                .child(div().h(px(4.)))
                .child(format!("{{{{host}}}}: @host = … in the file, or an environment of {} (secrets go in {}).", http::ENV_FILE, http::PRIVATE_ENV_FILE))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .child(div().flex().flex_col().flex_none().w(px(LIST_W)).h_full().border_r_1().border_color(color(c::BORDER)).child(self.render_list(cx)))
                .child(self.render_detail(cx))
                .into_any_element()
        };
        let menu = self.render_env_menu(cx);
        island().size_full().font_family(theme::fonts().ui).child(header).child(div().flex().flex_col().flex_1().min_h(px(0.)).child(body)).children(menu)
    }
}
