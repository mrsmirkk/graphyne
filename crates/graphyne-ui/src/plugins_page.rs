//! The Plugins page (an editor-area tab, like JetBrains' Settings › Plugins): installed
//! extensions with what they add, enable / disable, permissions, the colour theme; the
//! Gallery (the catalog of extensions, `crate::gallery`) to install and update them from — and
//! installing one from a .zip, a folder or an address, after a look at what it is and asks for.

use crate::assets::Icon;
use crate::components::{icon, tooltip};
use crate::gallery;
use crate::lua_bridge;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use crate::plugin_install::{self, Package};
use gpui::{App, Context, Entity, FocusHandle, Focusable, PathPromptOptions, SharedString, Subscription, Window, div, px};
use graphyne_core::gallery::Entry;
use graphyne_lua::PluginInfo;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

/// An extension picked for installing, waiting for Install / Cancel.
struct Pending {
    pkg: Package,
    /// Permissions ticked in the confirmation (off unless the user ticks them).
    allow: BTreeSet<String>,
    /// Where it was downloaded from.
    note: Option<String>,
    /// Permissions the installed version didn't ask for (an update).
    new: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Installed,
    Gallery,
}

pub struct PluginsPage {
    focus_handle: FocusHandle,
    pending: Option<Pending>,
    busy: bool,
    /// Result of the last install (text, error?).
    status: Option<(SharedString, bool)>,
    tab: Tab,
    /// The Gallery's filter.
    search: Entity<TextInput>,
    /// "From URL…": the address field, while it is open.
    url_input: Option<(Entity<TextInput>, Subscription)>,
    /// The gallery extension being downloaded.
    downloading: Option<String>,
    /// The last update replaced a grammar library in use: "Restart now" next to the status.
    restart_needed: bool,
    _subs: Vec<Subscription>,
}

/// Download folders of this run.
static DOWNLOADS: AtomicUsize = AtomicUsize::new(0);

fn download_dir(what: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("graphyne-{what}-{}-{}", std::process::id(), DOWNLOADS.fetch_add(1, Ordering::Relaxed)))
}

/// "github.com" of "https://github.com/…"; "this computer" of a file:// address.
fn host(url: &str) -> &str {
    if url.starts_with("file:") {
        return "this computer";
    }
    url.split("://").nth(1).and_then(|rest| rest.split('/').next()).filter(|h| !h.is_empty()).unwrap_or(url)
}

impl Focusable for PluginsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PluginsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search the gallery", cx));
        let mut subs = vec![cx.subscribe(&search, |_, input, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Changed(_) => cx.notify(),
            TextInputEvent::Cancel => input.update(cx, |i, cx| i.set_text("", cx)),
            _ => {}
        })];
        if let Some(g) = gallery::get(cx) {
            subs.push(cx.observe(&g, |_, _, cx| cx.notify()));
        }
        Self { focus_handle: cx.focus_handle(), pending: None, busy: false, status: None, tab: Tab::Installed, search, url_input: None, downloading: None, restart_needed: false, _subs: subs }
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Gallery {
            if let Some(g) = gallery::get(cx) {
                g.update(cx, |g, cx| g.refresh(false, cx));
            }
        }
        cx.notify();
    }

    /// Show `pkg` for confirmation; an update starts from what the installed version was allowed.
    fn offer(&mut self, pkg: Package, note: Option<String>, cx: &mut Context<Self>) {
        let installed = lua_bridge::plugins(cx).iter().find(|p| p.id == pkg.id).cloned();
        let granted: BTreeSet<String> = installed.as_ref().map(|p| p.granted.iter().cloned().collect()).unwrap_or_default();
        let allow = pkg.requested.iter().filter(|p| granted.contains(*p)).cloned().collect();
        let new = match &installed {
            Some(old) => pkg.requested.iter().filter(|p| !old.requested.contains(p)).cloned().collect(),
            None => BTreeSet::new(),
        };
        if let Some(old) = self.pending.take() {
            plugin_install::discard(&old.pkg);
        }
        self.restart_needed = false;
        self.pending = Some(Pending { pkg, allow, note, new });
    }

    /// Install or update `entry` from the gallery: download it, check it against the catalog,
    /// then the confirmation — which an update asking for nothing new skips.
    fn install_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let plugins_dir = lua_bridge::plugins_dir(cx);
        self.busy = true;
        self.downloading = Some(entry.id.clone());
        self.status = Some((format!("Downloading {} {}…", entry.name, entry.version).into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = entry.clone();
            let result = cx
                .background_spawn(async move {
                    let dir = download_dir("gallery");
                    let fetched = (|| {
                        let unpacked = graphyne_core::gallery::download(&job, &dir)?;
                        let mut pkg = plugin_install::inspect(&unpacked, &plugins_dir)?;
                        graphyne_core::gallery::check_package(&job, &pkg.id, pkg.version.as_deref(), &pkg.requested)?;
                        pkg.staging = Some(dir.clone());
                        Ok::<_, String>(pkg)
                    })();
                    if fetched.is_err() {
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                    fetched
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.downloading = None;
                this.status = None;
                match result {
                    Ok(pkg) => {
                        let installed = lua_bridge::snapshot(cx).plugins.into_iter().find(|p| p.id == pkg.id);
                        let asks_more = installed.map(|old| pkg.requested.iter().any(|p| !old.requested.contains(p)));
                        let from = entry.download.as_ref().map(|d| host(&d.url).to_string()).unwrap_or_default();
                        this.offer(pkg, Some(format!("From the gallery ({from}); the download matches the SHA-256 in the catalog.")), cx);
                        if asks_more == Some(false) {
                            this.confirm(cx);
                        }
                    }
                    Err(e) => this.status = Some((format!("Can't install {}: {e}", entry.name).into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// "From URL…": the address field under the header.
    fn open_url_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            self.status = None;
        }
        if self.url_input.is_none() {
            let input = cx.new(|cx| TextInput::new("https://…/extension.zip", cx));
            let sub = cx.subscribe(&input, |this, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Submit => this.install_from_url(cx),
                TextInputEvent::Cancel => {
                    this.url_input = None;
                    cx.notify();
                }
                _ => {}
            });
            self.url_input = Some((input, sub));
        }
        if let Some((input, _)) = &self.url_input {
            window.focus(&input.focus_handle(cx));
        }
        cx.notify();
    }

    fn install_from_url(&mut self, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.url_input else { return };
        let url = input.read(cx).text().trim().to_string();
        if url.is_empty() || self.busy {
            return;
        }
        let plugins_dir = lua_bridge::plugins_dir(cx);
        self.busy = true;
        self.status = Some((format!("Downloading from {}…", host(&url)).into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = url.clone();
            let result = cx
                .background_spawn(async move {
                    let dir = download_dir("url");
                    // The zip is unpacked into a folder of its own; the download itself goes.
                    let pkg = graphyne_core::gallery::fetch_zip(&job, &dir).and_then(|zip| plugin_install::inspect(&zip, &plugins_dir));
                    let _ = std::fs::remove_dir_all(&dir);
                    pkg
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.status = None;
                match result {
                    Ok(pkg) => {
                        this.url_input = None;
                        this.offer(pkg, Some(format!("Downloaded from {}. There is nothing to check it against: install only what you trust.", host(&url))), cx);
                    }
                    Err(e) => this.status = Some((format!("Can't install it: {e}").into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// "Install from file…" (a .zip) / "From folder…": pick it, then show what it is.
    fn pick(&mut self, folder: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let plugins_dir = lua_bridge::plugins_dir(cx);
        let picked = cx.prompt_for_paths(PathPromptOptions { files: !folder, directories: folder, multiple: false, prompt: Some("Install".into()), directory: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.busy = true;
                this.status = Some(("Reading the extension…".into(), false));
                cx.notify();
            })
            .ok();
            let result = cx.background_spawn(async move { plugin_install::inspect(&path, &plugins_dir) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.status = None;
                match result {
                    Ok(pkg) => this.offer(pkg, None, cx),
                    Err(e) => this.status = Some((format!("Can't install it: {e}").into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.pending.take() {
            cx.background_spawn(async move { plugin_install::discard(&p.pkg) }).detach();
        }
        cx.notify();
    }

    /// Install the pending extension: copy it in, enable it, allow what was ticked.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(Pending { pkg, allow, .. }) = self.pending.take() else { return };
        self.restart_needed = false;
        let plugins_dir = lua_bridge::plugins_dir(cx);
        self.busy = true;
        self.status = Some((format!("Installing {}…", pkg.name).into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = pkg.clone();
            let result = cx.background_spawn(async move { plugin_install::install(&job, &plugins_dir) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(installed) => {
                        lua_bridge::set_enabled(&pkg.id, true, cx);
                        for perm in &pkg.requested {
                            lua_bridge::set_permission(&pkg.id, perm, allow.contains(perm), cx);
                        }
                        let what = if pkg.replaces.is_some() { "Updated" } else { "Installed" };
                        let version = pkg.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
                        log::info!("{what} {}{version} in {}", pkg.name, installed.dest.display());
                        let restart = if installed.restart_needed { " Its new grammar library is loaded after a restart: the old one is in use." } else { "" };
                        this.restart_needed = installed.restart_needed;
                        this.status = Some((format!("{what} {}{version}.{restart}", pkg.name).into(), false));
                    }
                    Err(e) => this.status = Some((format!("Not installed: {e}").into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The confirmation: what the extension is, what it asks for, Install / Cancel.
    fn render_pending(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let Pending { pkg, allow, note, new } = self.pending.as_ref()?;
        let verb = if pkg.replaces.is_some() { "Update" } else { "Install" };
        let version = match (&pkg.replaces, &pkg.version) {
            (Some(Some(old)), Some(new)) if old != new => format!("{old} → {new}"),
            (_, Some(v)) => v.clone(),
            _ => String::new(),
        };
        let place = match &pkg.replaces {
            Some(_) => format!("Replaces the installed plugins\\{} (the old one goes to the Recycle Bin); what you allowed it stays.", pkg.id),
            None => format!("Goes into the plugins folder as {}, enabled.", pkg.id),
        };
        let perms = pkg.requested.iter().enumerate().map(|(ix, perm)| {
            let on = allow.contains(perm);
            let is_new = new.contains(perm);
            let name = perm.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(2.))
                .child(
                    div()
                        .id(("install-perm", ix))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .cursor_pointer()
                        .when(on, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).child(icon(Icon::Check, 10., color(0xFFFFFF))))
                        .when(!on, |d| d.border_color(color(c::TEXT_FAINT)).hover(|s| s.border_color(color(c::TEXT_MUTED))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.pending.as_mut() {
                                if !p.allow.remove(&name) {
                                    p.allow.insert(name.clone());
                                }
                            }
                            cx.notify();
                        })),
                )
                .child(div().text_color(color(c::TEXT)).child(perm.clone()))
                .when(is_new, |d| {
                    d.child(div().px(px(6.)).rounded(px(4.)).bg(color_a(c::YELLOW, 0.16)).text_size(px(10.5)).text_color(color(c::YELLOW)).child("NEW"))
                })
                .child(div().text_color(color(c::TEXT_DIM)).child(permission_help(perm)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .mt(px(14.))
                .p(px(16.))
                .rounded(px(8.))
                .border_1()
                .border_color(color(c::ACCENT))
                .bg(color_a(c::ACCENT, 0.06))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(Icon::Puzzle, 16., color(c::ACCENT)))
                        .child(div().text_size(px(theme::UI_TEXT + 1.)).text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("{verb} {}?", pkg.name)))
                        .when(!version.is_empty(), |d| d.child(div().text_color(color(c::TEXT_DIM)).child(version)))
                        .when_some(pkg.author.clone(), |d, a| d.child(div().text_color(color(c::TEXT_DIM)).child(format!("· {a}")))),
                )
                .when_some(pkg.description.clone(), |d, desc| d.child(div().text_color(color(c::TEXT_MUTED)).child(desc)))
                .child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(place))
                .when_some(note.clone(), |d, note| d.child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(note)))
                .child(div().pt(px(4.)).text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(if pkg.requested.is_empty() {
                    "IT ASKS FOR NO PERMISSIONS — it runs inside Graphyne's Lua sandbox"
                } else {
                    "IT ASKS FOR — off unless you tick them (you can change them later)"
                }))
                .children(perms)
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .pt(px(6.))
                        .child(button("install-confirm", verb, true).on_click(cx.listener(|this, _, _, cx| this.confirm(cx))))
                        .child(button("install-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))),
                ),
        )
    }
}

/// What each permission unlocks, shown next to its toggle.
fn permission_help(p: &str) -> &'static str {
    match p {
        "os" => "run programs and delete / rename files (os.*)",
        "io" => "run shell commands through io.popen",
        "ffi" => "call C code through the LuaJIT FFI",
        "native" => "load its grammar library — native machine code, outside the Lua sandbox",
        _ => "unknown permission",
    }
}

fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .cursor_pointer()
        .text_size(px(theme::UI_SMALL))
        .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)))
        .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
        .child(label.into())
}

fn section(label: &'static str) -> gpui::Div {
    div().pt(px(18.)).pb(px(8.)).text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(label)
}

impl PluginsPage {
    fn plugin_card(&self, ix: usize, p: PluginInfo, notes: Vec<String>, update: Option<Entry>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = p.id.clone();
        let enabled = p.enabled;
        let update_button = update.map(|entry| {
            let downloading = self.downloading.as_deref() == Some(entry.id.as_str());
            let label = if downloading { "Downloading…".to_string() } else { format!("Update to {}", entry.version) };
            button(("plugin-update", ix), label, !downloading)
                .tooltip(tooltip("A newer version is in the gallery", None))
                .on_click(cx.listener(move |this, _, _, cx| this.install_entry(entry.clone(), cx)))
        });
        let (status, status_color) = match (&p.error, p.enabled, p.loaded) {
            (Some(e), _, _) => (format!("Error: {e}"), c::RED),
            (None, false, _) => ("Disabled".to_string(), c::TEXT_DIM),
            (None, true, true) => ("Active".to_string(), c::GREEN),
            (None, true, false) => ("Not loaded".to_string(), c::TEXT_DIM),
        };
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(Icon::Puzzle, 16., color(if enabled { c::ACCENT } else { c::TEXT_DIM })))
            .child(div().text_size(px(theme::UI_TEXT + 1.)).text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(p.name.clone()))
            .when_some(p.version.clone(), |d, v| d.child(div().text_color(color(c::TEXT_DIM)).child(v)))
            .when_some(p.author.clone(), |d, a| d.child(div().text_color(color(c::TEXT_DIM)).child(format!("· {a}"))))
            .child(div().flex_1())
            .children(update_button)
            .child({
                let id = id.clone();
                button(("plugin-toggle", ix), if enabled { "Disable" } else { "Enable" }, !enabled)
                    .on_click(cx.listener(move |_, _, _, cx| lua_bridge::set_enabled(&id, !enabled, cx)))
            });
        let permissions = p.requested.iter().enumerate().map(|(pi, perm)| {
            let granted = p.granted.contains(perm);
            let (id, perm_name) = (id.clone(), perm.clone());
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(2.))
                .child(
                    div()
                        .id(("plugin-perm", ix * 16 + pi))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .cursor_pointer()
                        .when(granted, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).child(icon(Icon::Check, 10., color(0xFFFFFF))))
                        .when(!granted, |d| d.border_color(color(c::TEXT_FAINT)).hover(|s| s.border_color(color(c::TEXT_MUTED))))
                        .tooltip(tooltip(if granted { "Allowed — click to revoke" } else { "Not allowed — click to allow" }, None))
                        .on_click(cx.listener(move |_, _, _, cx| lua_bridge::set_permission(&id, &perm_name, !granted, cx))),
                )
                .child(div().text_color(color(c::TEXT)).child(perm.clone()))
                .child(div().text_color(color(c::TEXT_DIM)).child(permission_help(perm)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(14.))
            .mb(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(c::BORDER))
            .bg(color(c::POPUP))
            .when(!enabled, |d| d.opacity(0.75))
            .child(title)
            .when_some(p.description.clone(), |d, desc| d.child(div().text_color(color(c::TEXT_MUTED)).child(desc)))
            .when(!p.provides.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(6.)).children(p.provides.iter().map(|what| {
                    div().px(px(7.)).py(px(1.)).rounded(px(4.)).bg(color_a(c::ACCENT, 0.14)).text_size(px(11.5)).text_color(color(c::GIT_MODIFIED)).child(what.clone())
                })))
            })
            .when(!p.requested.is_empty(), |d| d.child(div().pt(px(4.)).text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child("PERMISSIONS")).children(permissions))
            .children(notes.into_iter().map(|n| div().flex().gap(px(6.)).text_color(color(c::YELLOW)).child(icon(Icon::Warning, 13., color(c::YELLOW))).child(n)))
            .child(div().text_size(px(11.5)).text_color(color(status_color)).child(status))
            .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(p.folder.display().to_string()))
    }
}

/// "120 KB", "1.4 MB".
fn size_text(bytes: u64) -> String {
    match bytes {
        b if b >= 1024 * 1024 => format!("{:.1} MB", b as f64 / (1024. * 1024.)),
        b => format!("{} KB", b.div_ceil(1024).max(1)),
    }
}

/// A tab of the page: "Installed" / "Gallery", with a count or a badge.
fn tab_chip(id: &'static str, label: &'static str, active: bool, count: Option<String>, badge: Option<String>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.))
        .h(px(30.))
        .px(px(12.))
        .rounded(px(6.))
        .cursor_pointer()
        .when(active, |d| d.bg(color_a(c::ACCENT, 0.14)).text_color(color(c::TEXT)))
        .when(!active, |d| d.text_color(color(c::TEXT_MUTED)).hover(|s| s.bg(color(c::HOVER)).text_color(color(c::TEXT))))
        .child(label)
        .when_some(count, |d, n| d.child(div().text_color(color(c::TEXT_DIM)).child(n)))
        .when_some(badge, |d, b| d.child(div().px(px(7.)).py(px(1.)).rounded(px(8.)).bg(color(c::ACCENT)).text_size(px(11.)).text_color(color(0xFFFFFF)).child(b)))
}

impl PluginsPage {
    /// One extension of the catalog: what it is, asks for, and Install / Update / Installed.
    fn gallery_card(&self, ix: usize, entry: Entry, installed: Option<Option<String>>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let downloading = self.downloading.as_deref() == Some(entry.id.as_str());
        let newer = installed.as_ref().map(|v| graphyne_core::gallery::is_newer(&entry.version, v.as_deref()));
        let action: gpui::AnyElement = if downloading {
            button(("gallery-busy", ix), "Downloading…", false).into_any_element()
        } else if let Some(why) = entry.unavailable.clone() {
            div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(why).into_any_element()
        } else if newer == Some(false) {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(theme::UI_SMALL))
                .text_color(color(c::GREEN))
                .child(icon(Icon::Check, 12., color(c::GREEN)))
                .child("Installed")
                .into_any_element()
        } else {
            let label = if newer == Some(true) { format!("Update to {}", entry.version) } else { "Install".to_string() };
            let e = entry.clone();
            button(("gallery-install", ix), label, true).on_click(cx.listener(move |this, _, _, cx| this.install_entry(e.clone(), cx))).into_any_element()
        };
        let installed_text = match (&installed, newer) {
            (Some(Some(v)), Some(true)) => Some(format!("installed: {v}")),
            _ => None,
        };
        let perms = entry.permissions.iter().enumerate().map(|(pi, p)| {
            let col = if p == "native" { c::RED } else { c::YELLOW };
            div()
                .id(("gallery-perm", ix * 8 + pi))
                .px(px(7.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(color_a(col, 0.14))
                .text_size(px(11.5))
                .text_color(color(col))
                .child(p.clone())
                .tooltip(tooltip(permission_help(p), None))
        });
        let facts = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(px(11.5))
            .text_color(color(c::TEXT_DIM))
            .when(entry.permissions.is_empty(), |d| d.child("No permissions: runs in the Lua sandbox"))
            .children(perms)
            .when_some(entry.download.as_ref().and_then(|d| d.size), |d, size| d.child(size_text(size)))
            .when_some(installed_text, |d, t| d.child(t))
            .when_some(entry.homepage.clone(), |d, url| {
                d.child(
                    div()
                        .id(("gallery-home", ix))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.text_color(color(c::ACCENT)))
                        .child(icon(Icon::Globe, 12., color(c::TEXT_DIM)))
                        .child("Source")
                        .tooltip(tooltip(url.clone(), None))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(14.))
            .mb(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(if newer == Some(true) { c::ACCENT } else { c::BORDER }))
            .bg(color(c::POPUP))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::Puzzle, 16., color(c::ACCENT)))
                    .child(div().text_size(px(theme::UI_TEXT + 1.)).text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(entry.name.clone()))
                    .child(div().text_color(color(c::TEXT_DIM)).child(entry.version.clone()))
                    .when_some(entry.author.clone(), |d, a| d.child(div().text_color(color(c::TEXT_DIM)).child(format!("· {a}"))))
                    .child(div().flex_1())
                    .child(action),
            )
            .when_some(entry.description.clone(), |d, desc| d.child(div().text_color(color(c::TEXT_MUTED)).child(desc)))
            .child(facts)
    }

    /// The Gallery tab: search, the catalog's state, its extensions.
    fn gallery_body(&self, plugins: &[PluginInfo], cx: &mut Context<Self>) -> gpui::Div {
        let (entries, loading, error, url) = match gallery::get(cx) {
            Some(g) => {
                let g = g.read(cx);
                (g.entries.clone(), g.loading, g.error.clone(), g.url.clone())
            }
            None => (Vec::new(), false, None, String::new()),
        };
        let own = url == graphyne_core::gallery::CATALOG_URL;
        let query = self.search.read(cx).text().trim().to_lowercase();
        let shown: Vec<Entry> = entries
            .iter()
            .filter(|e| {
                query.is_empty()
                    || [Some(&e.name), Some(&e.id), e.description.as_ref(), e.author.as_ref()].into_iter().flatten().any(|t| t.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_1()
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(c::POPUP_BORDER))
                    .bg(color(c::POPUP))
                    .child(icon(Icon::Search, 13., color(c::TEXT_DIM)))
                    .child(div().flex_1().child(self.search.clone())),
            )
            .child(button("gallery-refresh", if loading { "Reading…" } else { "Refresh" }, false).tooltip(tooltip("Read the catalog again", None)).on_click(cx.listener(|_, _, _, cx| {
                if let Some(g) = gallery::get(cx) {
                    g.update(cx, |g, cx| g.refresh(true, cx));
                }
            })));
        let source = if own { "the Graphyne catalog".to_string() } else { url.clone() };
        // A long address of another catalog ends in "…" (it is in Settings in full).
        let line = |text: String| div().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(text);
        let info = match (&error, loading, entries.len()) {
            (Some(e), _, _) => div().flex().items_center().gap(px(6.)).text_color(color(c::RED)).child(icon(Icon::Error, 13., color(c::RED))).child(div().flex_1().min_w(px(0.)).child(format!("Can't read {source}: {e}"))),
            (None, true, 0) => div().flex().text_color(color(c::TEXT_MUTED)).child(line(format!("Reading {source}…"))),
            (None, _, n) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(color(c::TEXT_DIM))
                .child(line(format!("{n} extension{} in {source}", if n == 1 { "" } else { "s" })))
                .when(own, |d| {
                    d.child("·").child(
                        div()
                            .id("gallery-add-yours")
                            .cursor_pointer()
                            .text_color(color(c::ACCENT))
                            .hover(|s| s.underline())
                            .child("Add yours")
                            .tooltip(tooltip(graphyne_core::gallery::CATALOG_PAGE, None))
                            .flex_none()
                            .on_click(|_, _, cx| cx.open_url(graphyne_core::gallery::CATALOG_PAGE)),
                    )
                }),
        };
        let cards: Vec<gpui::AnyElement> = shown
            .into_iter()
            .enumerate()
            .map(|(ix, e)| {
                let installed = plugins.iter().find(|p| p.id == e.id).map(|p| p.version.clone());
                self.gallery_card(ix, e, installed, cx).into_any_element()
            })
            .collect();
        let empty = cards.is_empty() && !loading && error.is_none();
        div()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().pt(px(10.)).pb(px(12.)).text_size(px(theme::UI_SMALL)).child(info))
            .when(empty, |d| {
                d.child(div().p(px(18.)).rounded(px(8.)).border_1().border_color(color(c::BORDER)).text_color(color(c::TEXT_DIM)).child(if query.is_empty() {
                    "The catalog lists no extensions yet."
                } else {
                    "Nothing in the gallery matches."
                }))
            })
            .children(cards)
    }
}

impl Render for PluginsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = lua_bridge::snapshot(cx);
        let active_theme = theme::active_theme();
        let mut themes: Vec<(String, String, String)> = theme::BUILTIN_THEMES.iter().map(|t| (t.to_string(), t.to_string(), "built-in".to_string())).collect();
        themes.extend(theme::theme_list().into_iter().map(|(name, plugin)| (name.clone(), name, plugin.map(|p| format!("from {p}")).unwrap_or_else(|| "from init.lua".into()))));
        let plugins_dir = snapshot.plugins_dir.display().to_string();
        let count = snapshot.plugins.len();
        // Newer versions in the gallery of what is installed.
        let updates: Vec<Option<Entry>> = match gallery::get(cx) {
            Some(g) => {
                let g = g.read(cx);
                snapshot.plugins.iter().map(|p| g.update_for(p).cloned()).collect()
            }
            None => vec![None; count],
        };
        let update_count = updates.iter().flatten().count();
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(icon(Icon::Puzzle, 22., color(c::ACCENT)))
            .child(div().text_size(px(20.)).text_color(color(c::TEXT)).child("Plugins"))
            // Buttons sit right after the title; the folder itself opens in Explorer.
            .child(div().w(px(8.)))
            .child(button("plugins-open-folder", "Open folder", false).on_click(cx.listener(|_, _, _, cx| {
                let dir = lua_bridge::plugins_dir(cx);
                cx.reveal_path(&dir);
            })))
            .child(button("plugins-reload", "Reload", false).on_click(cx.listener(|_, _, _, cx| lua_bridge::send(graphyne_lua::ToLua::Reload, cx))))
            .child(div().flex_1())
            .child(
                button("plugins-install-file", "Install from file…", true)
                    .tooltip(tooltip("Install an extension from a .zip", None))
                    .on_click(cx.listener(|this, _, _, cx| this.pick(false, cx))),
            )
            .child(
                button("plugins-install-folder", "From folder…", false)
                    .tooltip(tooltip("Install an extension from a folder (it is copied)", None))
                    .on_click(cx.listener(|this, _, _, cx| this.pick(true, cx))),
            )
            .child(
                button("plugins-install-url", "From URL…", false)
                    .tooltip(tooltip("Download an extension's .zip and install it", None))
                    .on_click(cx.listener(|this, _, window, cx| this.open_url_input(window, cx))),
            );
        let restart_needed = self.restart_needed;
        let status = self.status.clone().map(|(text, error)| {
            div()
                .mt(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(color(if error { c::RED } else { c::TEXT_MUTED }))
                .when(error, |d| d.child(icon(Icon::Error, 13., color(c::RED))))
                .child(div().flex_1().min_w(px(0.)).child(text))
                .when(restart_needed && !error, |d| d.child(button("plugins-restart", "Restart now", true).on_click(|_, _, cx| crate::restart_app(cx))))
        });
        let url_row = self.url_input.as_ref().map(|(input, _)| {
            div()
                .mt(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .flex_1()
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color(c::ACCENT))
                        .bg(color(c::POPUP))
                        .child(icon(Icon::Globe, 13., color(c::TEXT_DIM)))
                        .child(div().flex_1().child(input.clone())),
                )
                .child(button("plugins-url-install", "Download", true).on_click(cx.listener(|this, _, _, cx| this.install_from_url(cx))))
                .child(button("plugins-url-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                    this.url_input = None;
                    cx.notify();
                })))
        });
        let pending = self.render_pending(cx);
        let tabs = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .mt(px(16.))
            .pb(px(4.))
            .border_b_1()
            .border_color(color(c::BORDER))
            .child(tab_chip("plugins-tab-installed", "Installed", self.tab == Tab::Installed, Some(count.to_string()), None).on_click(cx.listener(|this, _, _, cx| this.show_tab(Tab::Installed, cx))))
            .child(
                tab_chip("plugins-tab-gallery", "Gallery", self.tab == Tab::Gallery, None, (update_count > 0).then(|| format!("{update_count} update{}", if update_count == 1 { "" } else { "s" })))
                    .on_click(cx.listener(|this, _, _, cx| this.show_tab(Tab::Gallery, cx))),
            );
        let body = match self.tab {
            Tab::Gallery => {
                let plugins = snapshot.plugins.clone();
                div().pt(px(14.)).child(self.gallery_body(&plugins, cx))
            }
            Tab::Installed => {
                let theme_row = div().flex().flex_wrap().gap(px(8.)).children(themes.into_iter().enumerate().map(|(ix, (key, name, origin))| {
                    let selected = key == active_theme;
                    div()
                        .id(("theme", ix))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .cursor_pointer()
                        .border_color(color(if selected { c::ACCENT } else { c::BORDER }))
                        .when(selected, |d| d.bg(color_a(c::ACCENT, 0.12)))
                        .when(!selected, |d| d.hover(|s| s.bg(color(c::HOVER))))
                        .child(icon(Icon::Palette, 15., color(if selected { c::ACCENT } else { c::TEXT_MUTED })))
                        .child(div().flex().flex_col().child(div().text_color(color(c::TEXT)).child(name)).child(div().text_size(px(11.)).text_color(color(c::TEXT_DIM)).child(origin)))
                        .on_click(cx.listener(move |_, _, _, cx| lua_bridge::choose_theme(key.clone(), cx)))
                }));
                let cards: Vec<_> = snapshot
                    .plugins
                    .into_iter()
                    .zip(updates)
                    .enumerate()
                    .map(|(ix, (p, update))| {
                        let notes = snapshot.notes.get(&p.id).cloned().unwrap_or_default();
                        self.plugin_card(ix, p, notes, update, cx).into_any_element()
                    })
                    .collect();
                let init = snapshot.init_file.display().to_string();
                div()
                    .child(section("THEME"))
                    .child(theme_row)
                    .child(section("INSTALLED"))
                    .when(count == 0, |d| {
                        d.child(
                            div()
                                .p(px(18.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color(c::BORDER))
                                .text_color(color(c::TEXT_DIM))
                                .child(format!("No plugins yet. Find one in the Gallery, install one from a .zip or a folder (buttons above), or put a plugin folder (with init.lua and plugin.json) into {plugins_dir} — it is picked up immediately.")),
                        )
                    })
                    .children(cards)
                    .child(section("YOUR SETTINGS"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child(format!("init.lua: {init}")))
                            .child(button("plugins-open-init", "Open init.lua", false).on_click(cx.listener(|_, _, _, cx| lua_bridge::request_open_init(cx)))),
                    )
            }
        };
        div()
            .id("plugins-page")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_y_scroll()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .child(div().max_w(px(860.)).mx_auto().px(px(28.)).py(px(24.)).child(header).children(status).children(url_row).children(pending).child(tabs).child(body))
    }
}
