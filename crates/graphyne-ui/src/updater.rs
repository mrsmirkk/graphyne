//! Updates (one for the whole app, shown in every project window): look for a newer Graphyne
//! on GitHub at start and twice a day (Settings → Updates), or when asked (Check for Updates);
//! download it, check its SHA-256, put it over this copy and restart into it. The work itself
//! is `graphyne_core::update`.

use crate::app_settings;
use crate::assets::Icon;
use crate::components::icon;
use crate::theme::{self, c, color, color_a};
use gpui::{App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder, px};
use graphyne_core::update::{self, Release};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release),
    /// Installed over this copy: a restart runs it. (An installed copy: the new version's
    /// installer is downloaded and checked; Restart now runs it.)
    Ready(Release),
    Failed(String),
}

pub struct Updater {
    phase: Phase,
    /// The card is up in the project windows.
    card: bool,
    /// "Later" on this version: the twice-a-day check doesn't bring it back.
    dismissed: Option<String>,
    dev_build: bool,
    /// The checked installer of the new version (a copy the installer put in place), run by
    /// Restart now.
    setup: Option<std::path::PathBuf>,
    /// A command the failed card offers to copy (installing the update by hand).
    copy: Option<String>,
    _work: Option<Task<()>>,
    _timer: Task<()>,
}

struct GlobalUpdater(Entity<Updater>);
impl Global for GlobalUpdater {}

/// At start: remove what the last update left and start the timer of the automatic check.
pub fn init(cx: &mut App) {
    let dev_build = update::app_dir().is_some_and(|d| update::is_dev_build(&d));
    if let Some(dir) = update::app_dir().filter(|_| !dev_build) {
        // Right after Restart now the old copy may still be exiting, its graphyne.exe in use:
        // try again for a minute.
        cx.spawn(async move |cx| {
            for _ in 0..30 {
                let dir = dir.clone();
                if cx.background_spawn(async move { update::clean_up(&dir) }).await {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }
    // The installer an update ran. It started this copy and may still be finishing (its file is
    // in use until it exits): try again for a minute.
    if let Some(state) = graphyne_core::session::state_dir() {
        let kept = state.clone();
        cx.background_spawn(async move { update::clean_kept_debs(&kept) }).detach();
        let dir = state.join("update");
        cx.spawn(async move |cx| {
            for _ in 0..30 {
                let dir = dir.clone();
                let gone = cx.background_spawn(async move { !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() }).await;
                if gone {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }
    let updater = cx.new(|cx: &mut Context<Updater>| Updater {
        phase: Phase::Idle,
        card: false,
        dismissed: None,
        dev_build,
        setup: None,
        copy: None,
        _work: None,
        _timer: cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(20)).await;
            loop {
                let ok = this.update(cx, |u, cx| {
                    if app_settings::get(cx).check_updates && !u.dev_build {
                        u.check(false, cx);
                    }
                });
                if ok.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(12 * 3600)).await;
            }
        }),
    });
    // The .deb the last Restart now couldn't install: say why and how to do it by hand.
    if let Some((reason, deb)) = graphyne_core::session::state_dir().and_then(|s| update::failed_deb_install(&s)) {
        let version = deb.file_name().map(|n| n.to_string_lossy().trim_start_matches("Graphyne-").trim_end_matches("-linux-x64.deb").to_string()).unwrap_or_default();
        let command = format!("sudo apt install '{}'", deb.display());
        updater.update(cx, |u, _| {
            u.phase = Phase::Failed(format!("Graphyne {version} wasn't installed: {reason}. Install it from a terminal:\n{command}"));
            u.copy = Some(command);
            u.card = true;
        });
    }
    cx.set_global(GlobalUpdater(updater));
}

/// The checked installer Restart now runs, when the update is one.
pub fn pending_setup(cx: &App) -> Option<std::path::PathBuf> {
    get(cx)?.read(cx).setup.clone()
}

pub fn get(cx: &App) -> Option<Entity<Updater>> {
    cx.try_global::<GlobalUpdater>().map(|g| g.0.clone())
}

/// The restart after an update didn't happen: say so on the card.
pub fn failed(message: String, cx: &mut App) {
    if let Some(u) = get(cx) {
        u.update(cx, |u, cx| {
            u.phase = Phase::Failed(message);
            u.copy = None;
            u.card = true;
            cx.notify();
        });
    }
}

/// Check for Updates (menu, Search Everywhere): the card shows what it finds.
pub fn check_now(cx: &mut App) {
    if let Some(u) = get(cx) {
        u.update(cx, |u, cx| u.check(true, cx));
    }
}

impl Updater {
    fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        // No package Graphyne can put in place here (macOS for now): only Check for Updates
        // says so, the automatic check stays quiet.
        if !update::can_update_itself() {
            if manual {
                self.phase = Phase::Failed("Graphyne can't update itself on this system yet: download the new version from the Releases page on GitHub.".into());
                self.card = true;
                cx.notify();
            }
            return;
        }
        match &self.phase {
            // Busy, or already found / installed: a manual check just shows that again.
            Phase::Checking | Phase::Downloading(_) | Phase::Ready(_) | Phase::Available(_) if manual => {
                self.card = true;
                cx.notify();
                return;
            }
            Phase::Checking | Phase::Downloading(_) | Phase::Ready(_) => return,
            // The card saying how to install the update by hand stays until it's closed.
            Phase::Failed(_) if !manual && self.card && self.copy.is_some() => return,
            _ => {}
        }
        self.phase = Phase::Checking;
        self.copy = None;
        // The automatic check never takes away a card that is up: it may be the answer to a
        // Check for Updates a moment ago ("Graphyne is up to date"), still being read.
        self.card |= manual;
        cx.notify();
        let work = cx.background_spawn(async { update::check() });
        self._work = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |u, cx| {
                match found {
                    Ok(Some(release)) => {
                        u.card = u.card || manual || u.dismissed.as_deref() != Some(release.version.as_str());
                        u.phase = Phase::Available(release);
                    }
                    Ok(None) => u.phase = Phase::UpToDate,
                    Err(e) => {
                        log::warn!("update check: {e}");
                        u.phase = Phase::Failed(format!("Couldn't reach GitHub: {e}"));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let Phase::Available(release) = self.phase.clone() else { return };
        let (Some(app), Some(state)) = (update::app_dir(), graphyne_core::session::state_dir()) else {
            self.phase = Phase::Failed("Graphyne can't tell where it runs from.".into());
            cx.notify();
            return;
        };
        self.phase = Phase::Downloading(release.clone());
        cx.notify();
        let dir = state.join("update");
        let work = cx.background_spawn(async move {
            let staged = update::download(&release, &dir)?;
            if update::is_setup(&release) {
                // Run by Restart now; the folder goes at the next start.
                return Ok((release, Some(staged)));
            }
            let result = update::put_in_place(&staged, &app);
            let _ = std::fs::remove_dir_all(&dir);
            result.map(|_| (release, None))
        });
        self._work = Some(cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |u, cx| {
                u.phase = match done {
                    Ok((release, setup)) => {
                        u.setup = setup;
                        Phase::Ready(release)
                    }
                    Err(e) => {
                        log::warn!("update: {e}");
                        Phase::Failed(format!("The update failed: {e}. This copy wasn't changed."))
                    }
                };
                u.card = true;
                cx.notify();
            })
            .ok();
        }));
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        if let Phase::Available(r) = &self.phase {
            self.dismissed = Some(r.version.clone());
        }
        if matches!(self.phase, Phase::UpToDate | Phase::Failed(_)) {
            self.phase = Phase::Idle;
            self.copy = None;
        }
        self.card = false;
        cx.notify();
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.0} MB", (bytes as f64 / 1_048_576.).max(1.))
}

/// The card at the bottom right of a project window, while there is something to say.
pub fn render_card(cx: &App) -> Option<gpui::AnyElement> {
    let entity = get(cx)?;
    let u = entity.read(cx);
    if !u.card || matches!(u.phase, Phase::Idle) {
        return None;
    }
    let current = update::current_version();
    let button = |id: &'static str, label: &'static str, primary: bool| {
        div()
            .id(id)
            .flex()
            .items_center()
            .h(px(28.))
            .px(px(12.))
            .rounded(px(6.))
            .border_1()
            .cursor_pointer()
            .text_size(px(theme::UI_SMALL))
            .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::ACCENT, 0.85))))
            .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
            .child(label)
    };
    let hide = {
        let entity = entity.clone();
        move |label: &'static str| button("update-hide", label, false).on_click({
            let entity = entity.clone();
            move |_, _, cx| entity.update(cx, |u, cx| u.hide(cx))
        })
    };
    let open_page = |id: &'static str, label: &'static str, url: String| button(id, label, false).on_click(move |_, _, cx| cx.open_url(&url));
    let (ic, tint, title, text, buttons): (Icon, u32, SharedString, SharedString, Vec<gpui::AnyElement>) = match &u.phase {
        Phase::Idle => return None,
        Phase::Checking => (Icon::Refresh, c::TEXT_MUTED, "Checking for updates…".into(), format!("You have Graphyne {current}.").into(), vec![hide("Hide").into_any_element()]),
        Phase::UpToDate => (Icon::Check, c::GREEN, "Graphyne is up to date".into(), format!("{current} is the newest version.").into(), vec![hide("OK").into_any_element()]),
        Phase::Available(r) if u.dev_build => (
            Icon::Sparkle,
            c::ACCENT,
            format!("Graphyne {} is out", r.version).into(),
            format!("You have {current}. This copy runs from a cargo build folder, so it isn't replaced: update it with git pull and cargo build.").into(),
            vec![open_page("update-notes", "What's new", r.page.clone()).into_any_element(), hide("Later").into_any_element()],
        ),
        Phase::Available(r) => {
            let entity = entity.clone();
            (
                Icon::Sparkle,
                c::ACCENT,
                format!("Graphyne {} is out", r.version).into(),
                format!(
                    "You have {current}. The update ({}) is checked against its SHA-256 and replaces this copy; settings, plugins you installed and projects stay.",
                    mb(r.size)
                )
                .into(),
                vec![
                    button("update-install", "Update", true).on_click(move |_, _, cx| entity.update(cx, |u, cx| u.install(cx))).into_any_element(),
                    open_page("update-notes", "What's new", r.page.clone()).into_any_element(),
                    hide("Later").into_any_element(),
                ],
            )
        }
        Phase::Downloading(r) => (
            Icon::ArrowDown,
            c::ACCENT,
            format!("Downloading Graphyne {}…", r.version).into(),
            format!("{} ({}), then it's checked and put in place.", r.zip_name, mb(r.size)).into(),
            vec![hide("Hide").into_any_element()],
        ),
        Phase::Ready(r) if u.setup.is_some() => (
            Icon::Check,
            c::GREEN,
            format!("Graphyne {} is downloaded", r.version).into(),
            if cfg!(windows) {
                "Restart now installs it (an all-users install asks for administrator rights). Your projects open again as they are now; unsaved files are saved first."
            } else {
                "Restart now installs the package (the system asks for your password). Your projects open again as they are now; unsaved files are saved first."
            }
            .into(),
            vec![
                button("update-restart", "Restart now", true).on_click(|_, _, cx| crate::restart_app(cx)).into_any_element(),
                hide("Later").into_any_element(),
            ],
        ),
        Phase::Ready(r) => (
            Icon::Check,
            c::GREEN,
            format!("Graphyne {} is installed", r.version).into(),
            "Restart to use it. Your projects open again as they are now; unsaved files are saved first.".into(),
            vec![
                button("update-restart", "Restart now", true).on_click(|_, _, cx| crate::restart_app(cx)).into_any_element(),
                hide("Later").into_any_element(),
            ],
        ),
        Phase::Failed(e) => {
            let mut buttons = Vec::new();
            if let Some(command) = u.copy.clone() {
                buttons.push(button("update-copy", "Copy command", true).on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.clone()))).into_any_element());
            }
            buttons.push(open_page("update-page", "Releases page", update::RELEASES_PAGE.to_string()).into_any_element());
            buttons.push(hide("Close").into_any_element());
            (Icon::Warning, c::YELLOW, "Update failed".into(), e.clone().into(), buttons)
        }
    };
    Some(
        div()
            .id("update-card")
            .occlude()
            .absolute()
            .right(px(16.))
            .bottom(px(theme::STATUS_BAR_HEIGHT + 10.))
            .w(px(420.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(10.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(ic, 14., color(tint)))
                    .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(title)),
            )
            .child(div().text_color(color(c::TEXT_MUTED)).child(text))
            .child(div().flex().gap(px(8.)).children(buttons))
            .into_any_element(),
    )
}
