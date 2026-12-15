//! Search Everywhere (Double Shift / Ctrl+K): floating card over the workspace with
//! CamelHump fuzzy ranking over files, symbols of the active file and IDE actions.

use crate::assets::Icon;
use crate::components::{highlighted_label, icon, kbd};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, div, px, uniform_list};
use graphyne_core::fuzzy::fuzzy_filter;
use graphyne_syntax::{OutlineItem, SymbolKind};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdeAction {
    ToggleLeft,
    ToggleBottom,
    ToggleRight,
    Run,
    NewTerminal,
    DetachTerminal,
    FindInFiles,
    SaveAll,
    NewFile,
    NewFolder,
    OpenFile,
    SaveAs,
    CloseAllTabs,
    DatabasePanel,
    AddDatabase,
    NewDatabase,
    GitPanel,
    History,
    GitPull,
    GitPush,
    GitFetch,
    GitBranches,
    GitBlame,
    ToggleSoftWrap,
    SplitMove,
    LocalHistory,
    LocalHistoryProject,
    OpenFolder,
    CloseProject,
    Plugins,
    GitFileHistory,
    GitLinesHistory,
    CheckForUpdates,
    ReportProblem,
    Settings,
    PythonInterpreter,
    Quit,
}

/// (label, keymap command whose shortcut is shown, action).
const ACTIONS: &[(&str, &str, IdeAction)] = &[
    ("Run Current File", "run", IdeAction::Run),
    ("Toggle Left Panel", "toggle_left_panel", IdeAction::ToggleLeft),
    ("Toggle Bottom Panel", "toggle_terminal", IdeAction::ToggleBottom),
    ("Toggle Right Panel", "toggle_right_panel", IdeAction::ToggleRight),
    ("New Terminal", "new_terminal", IdeAction::NewTerminal),
    ("Detach / Attach Terminal", "detach_terminal", IdeAction::DetachTerminal),
    ("Find in Files", "find_in_files", IdeAction::FindInFiles),
    ("Save All", "save_all", IdeAction::SaveAll),
    ("New File…", "new_file", IdeAction::NewFile),
    ("New Folder…", "new_folder", IdeAction::NewFolder),
    ("Open File…", "open_file", IdeAction::OpenFile),
    ("Save As…", "save_as", IdeAction::SaveAs),
    ("Close All Tabs", "close_all_tabs", IdeAction::CloseAllTabs),
    ("Database: Show Panel", "", IdeAction::DatabasePanel),
    ("Database: Add SQLite File…", "", IdeAction::AddDatabase),
    ("Database: New SQLite Database…", "", IdeAction::NewDatabase),
    ("Git: Commit Changes", "", IdeAction::GitPanel),
    ("Git: Show History", "", IdeAction::History),
    ("Git: Pull", "git_pull", IdeAction::GitPull),
    ("Git: Push", "git_push", IdeAction::GitPush),
    ("Git: Fetch", "git_fetch", IdeAction::GitFetch),
    ("Git: Branches…", "git_branches", IdeAction::GitBranches),
    ("Git: Annotate with Blame", "git_blame", IdeAction::GitBlame),
    ("Git: History of This File", "git_file_history", IdeAction::GitFileHistory),
    ("Git: History of the Selected Lines", "git_lines_history", IdeAction::GitLinesHistory),
    ("Check for Updates…", "check_for_updates", IdeAction::CheckForUpdates),
    ("Report a Problem…", "report_problem", IdeAction::ReportProblem),
    ("Soft Wrap: On / Off for This File", "toggle_soft_wrap", IdeAction::ToggleSoftWrap),
    ("Local History: This File", "local_history", IdeAction::LocalHistory),
    ("Local History: Whole Project (recent changes)", "local_history_project", IdeAction::LocalHistoryProject),
    ("Split: Move Tab to the Other Half", "split_move", IdeAction::SplitMove),
    ("Open Folder…", "", IdeAction::OpenFolder),
    ("Close Project", "", IdeAction::CloseProject),
    ("Plugins", "", IdeAction::Plugins),
    ("Settings", "settings", IdeAction::Settings),
    ("Python: Select Interpreter…", "", IdeAction::PythonInterpreter),
    ("Exit", "exit", IdeAction::Quit),
];

#[derive(Clone, Debug)]
pub enum SearchItem {
    File(String),
    Symbol { row: usize },
    Action(IdeAction),
}

pub enum SearchEvent {
    Confirm(SearchItem),
    Dismiss,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Files,
    Symbols,
    Actions,
}

#[derive(Clone)]
struct Entry {
    item: SearchItem,
    label: String,
    detail: String,
    indices: Vec<u32>,
    shortcut: Option<String>,
    section: &'static str,
    symbol_kind: Option<SymbolKind>,
}

pub struct SearchEverywhere {
    input: Entity<TextInput>,
    files: Arc<Vec<String>>,
    symbols: Arc<Vec<OutlineItem>>,
    entries: Vec<Entry>,
    selected: usize,
    tab: Tab,
    /// Ctrl+E: only the recently opened files, newest first.
    recent: bool,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<SearchEvent> for SearchEverywhere {}

impl Focusable for SearchEverywhere {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl SearchEverywhere {
    pub fn new(files: Arc<Vec<String>>, symbols: Arc<Vec<OutlineItem>>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Search files, symbols and actions", cx));
        let sub = cx.subscribe(&input, |this, _, ev, cx| match ev {
            TextInputEvent::Changed(_) => this.update_results(cx),
            TextInputEvent::Submit => this.confirm(cx),
            TextInputEvent::Cancel => cx.emit(SearchEvent::Dismiss),
            TextInputEvent::Up => this.select_delta(-1, cx),
            TextInputEvent::Down => this.select_delta(1, cx),
        });
        let mut this = Self {
            input,
            files,
            symbols,
            entries: Vec::new(),
            selected: 0,
            tab: Tab::All,
            recent: false,
            scroll: UniformListScrollHandle::new(),
            _sub: sub,
        };
        this.update_results(cx);
        this
    }

    /// Recent Files (Ctrl+E): `files` newest first, the previous one selected, so Ctrl+E,
    /// Enter goes back to it.
    pub fn recent(files: Arc<Vec<String>>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(files, Arc::new(Vec::new()), cx);
        this.recent = true;
        this.tab = Tab::Files;
        this.input.update(cx, |i, cx| i.set_placeholder("Recent files", cx));
        this.update_results(cx);
        this
    }

    pub fn set_files(&mut self, files: Arc<Vec<String>>, cx: &mut Context<Self>) {
        self.files = files;
        self.update_results(cx);
    }

    fn select_delta(&mut self, d: isize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let n = self.entries.len() as isize;
        self.selected = ((self.selected as isize + d).rem_euclid(n)) as usize;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.entries.get(self.selected) {
            cx.emit(SearchEvent::Confirm(e.item.clone()));
        }
    }

    fn update_results(&mut self, cx: &mut Context<Self>) {
        let q = self.input.read(cx).text().trim().to_string();
        let mut entries = Vec::new();
        let want = |t: Tab| self.tab == Tab::All || self.tab == t;
        if want(Tab::Files) {
            let limit = if self.tab == Tab::Files { 200 } else { 40 };
            for m in fuzzy_filter(&self.files, &q, limit, true) {
                let rel = &self.files[m.index];
                let (dir, name) = match rel.rfind('/') {
                    Some(i) => (&rel[..i], &rel[i + 1..]),
                    None => ("", rel.as_str()),
                };
                let name_start = rel.chars().count() - name.chars().count();
                let name_indices: Vec<u32> = m.indices.iter().filter(|i| **i as usize >= name_start).map(|i| i - name_start as u32).collect();
                entries.push(Entry {
                    item: SearchItem::File(rel.clone()),
                    label: name.to_string(),
                    detail: dir.to_string(),
                    indices: name_indices,
                    shortcut: None,
                    section: "Files",
                    symbol_kind: None,
                });
            }
        }
        if want(Tab::Symbols) && !q.is_empty() || self.tab == Tab::Symbols {
            let names: Vec<String> = self.symbols.iter().map(|s| s.name.clone()).collect();
            for m in fuzzy_filter(&names, &q, 30, false) {
                let s = &self.symbols[m.index];
                entries.push(Entry {
                    item: SearchItem::Symbol { row: s.row },
                    label: s.name.clone(),
                    detail: format!("line {}", s.row + 1),
                    indices: m.indices,
                    shortcut: None,
                    section: "Symbols",
                    symbol_kind: Some(s.kind),
                });
            }
        }
        if want(Tab::Actions) {
            let labels: Vec<&str> = ACTIONS.iter().map(|a| a.0).collect();
            for m in fuzzy_filter(&labels, &q, 20, false) {
                let (label, command, action) = ACTIONS[m.index];
                entries.push(Entry {
                    item: SearchItem::Action(action),
                    label: label.to_string(),
                    detail: String::new(),
                    indices: m.indices,
                    shortcut: crate::keymap::shortcut(command, cx),
                    section: "Actions",
                    symbol_kind: None,
                });
            }
        }
        self.entries = entries;
        // Recent files: the first one is the file in front; the one before it is the pick.
        self.selected = if self.recent && q.is_empty() && self.entries.len() > 1 { 1 } else { 0 };
        cx.notify();
    }
}

impl Render for SearchEverywhere {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.entries.clone();
        let selected = self.selected;
        let tab = self.tab;
        let tabs = [(Tab::All, "All"), (Tab::Files, "Files"), (Tab::Symbols, "Symbols"), (Tab::Actions, "Actions")];
        div()
            .id("search-everywhere")
            .occlude()
            .w(px(700.))
            .max_h(px(520.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.55),
                offset: gpui::point(px(0.), px(18.)),
                blur_radius: px(48.),
                spread_radius: px(0.),
            }])
            .overflow_hidden()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .px(px(8.))
                    .pt(px(8.))
                    .when(self.recent, |d| d.child(div().px(px(6.)).py(px(4.)).text_color(color(c::TEXT)).child("Recent Files")))
                    .children(tabs.into_iter().filter(|_| !self.recent).map(|(t, label)| {
                        crate::components::header_tab(SharedString::from(format!("se-tab-{label}")), label, t == tab, true).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.tab = t;
                                this.update_results(cx);
                            },
                        ))
                    }))
                    .child(div().flex_1())
                    .child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(if self.recent {
                        crate::keymap::shortcut("recent_files", cx).unwrap_or_default()
                    } else {
                        "Double Shift".to_string()
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(44.))
                    .mx(px(8.))
                    .my(px(8.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(color(c::CANVAS))
                    .border_1()
                    .border_color(color(c::TAB_FOCUSED_BORDER))
                    .child(icon(Icon::Search, 16., color(c::TEXT_MUTED)))
                    .child(self.input.clone()),
            )
            .child(
                uniform_list("se-results", entries.len(), cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let e = &entries[ix];
                            let is_sel = ix == selected;
                            let first_in_section = ix == 0 || entries[ix - 1].section != e.section;
                            let leading = match &e.item {
                                SearchItem::File(rel) => crate::file_icons::file_icon(std::path::Path::new(rel)).into_any_element(),
                                SearchItem::Symbol { .. } => div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(16.))
                                    .rounded(px(4.))
                                    .bg(color(0x3A2F52))
                                    .text_color(color(0xC5A3F0))
                                    .text_size(px(10.))
                                    .child(e.symbol_kind.map(|k| k.badge()).unwrap_or("ƒ"))
                                    .into_any_element(),
                                SearchItem::Action(_) => icon(Icon::Bolt, 14., color(c::ACCENT)).into_any_element(),
                            };
                            div()
                                .id(ix)
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .h(px(30.))
                                .w_full()
                                .px(px(10.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .when(is_sel, |d| d.bg(color(c::ACCENT_SOFT)))
                                .when(!is_sel, |d| d.hover(|s| s.bg(color(c::HOVER))))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected = ix;
                                    this.confirm(cx);
                                }))
                                .child(leading)
                                .child(highlighted_label(&e.label, &e.indices, color(c::TEXT), color(c::MATCH)))
                                .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(12.)).text_color(color(c::TEXT_DIM)).child(e.detail.clone()))
                                .children(e.shortcut.clone().map(|s| div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(s)))
                                .when(first_in_section, |d| d.child(div().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(e.section)))
                        })
                        .collect()
                }))
                .track_scroll(self.scroll.clone())
                .px(px(6.))
                .h(px(380.)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .h(px(30.))
                    .px(px(14.))
                    .border_t_1()
                    .border_color(color(c::BORDER))
                    .text_size(px(11.5))
                    .text_color(color(c::TEXT_DIM))
                    .child(div().flex().items_center().gap(px(6.)).child(kbd("↑↓")).child("navigate"))
                    .child(div().flex().items_center().gap(px(6.)).child(kbd("Enter")).child("open"))
                    .child(div().flex().items_center().gap(px(6.)).child(kbd("Esc")).child("close"))
                    .child(div().flex_1())
                    .child(format!("{} files indexed", self.files.len())),
            )
    }
}
