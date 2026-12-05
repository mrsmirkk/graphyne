//! The extension gallery's catalog, one for the whole app (the work itself is
//! `graphyne_core::gallery`). Read when the Plugins page's Gallery is opened (again after a few
//! minutes), and 25 s after start and twice a day with the update check (Settings → Updates),
//! so the ☰ menu and the Plugins page can tell about newer versions of installed extensions.

use crate::{app_settings, lua_bridge};
use gpui::{App, AppContext, Context, Entity, Global, Task};
use graphyne_core::gallery::{self, Entry};
use graphyne_lua::PluginInfo;
use std::time::{Duration, Instant};

/// How long a read catalog is used before opening the Gallery reads it again.
const FRESH: Duration = Duration::from_secs(5 * 60);

pub struct Gallery {
    /// The last catalog read (kept while it is read again).
    pub entries: Vec<Entry>,
    pub loading: bool,
    /// Why the last read failed.
    pub error: Option<String>,
    /// The address the catalog comes from.
    pub url: String,
    loaded_at: Option<Instant>,
    _work: Option<Task<()>>,
    _timer: Task<()>,
}

struct GlobalGallery(Entity<Gallery>);
impl Global for GlobalGallery {}

pub fn init(cx: &mut App) {
    let gallery = cx.new(|cx: &mut Context<Gallery>| Gallery {
        entries: Vec::new(),
        loading: false,
        error: None,
        url: gallery::catalog_url(&app_settings::get(cx).gallery_url),
        loaded_at: None,
        _work: None,
        _timer: cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(25)).await;
            loop {
                let ok = this.update(cx, |g, cx| {
                    if app_settings::get(cx).check_updates {
                        g.refresh(true, cx);
                    }
                });
                if ok.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(12 * 3600)).await;
            }
        }),
    });
    cx.set_global(GlobalGallery(gallery));
}

pub fn get(cx: &App) -> Option<Entity<Gallery>> {
    cx.try_global::<GlobalGallery>().map(|g| g.0.clone())
}

impl Gallery {
    /// Read the catalog (`force`: even when the last read is recent).
    pub fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let url = gallery::catalog_url(&app_settings::get(cx).gallery_url);
        let same = url == self.url;
        if same && (self.loading || (!force && self.loaded_at.is_some_and(|t| t.elapsed() < FRESH))) {
            return;
        }
        if !same {
            self.entries.clear();
        }
        self.url = url.clone();
        self.loading = true;
        self.error = None;
        cx.notify();
        self._work = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn({
                let url = url.clone();
                async move { gallery::fetch(&url) }
            })
            .await;
            this.update(cx, |g, cx| {
                // The setting changed meanwhile: that read is under way.
                if g.url != url {
                    return;
                }
                g.loading = false;
                g.loaded_at = Some(Instant::now());
                match result {
                    Ok(entries) => g.entries = entries,
                    Err(e) => {
                        log::warn!("gallery {url}: {e}");
                        g.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The catalog's newer version of the installed extension `p`, if it can be installed here.
    pub fn update_for(&self, p: &PluginInfo) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == p.id && e.unavailable.is_none() && gallery::is_newer(&e.version, p.version.as_deref()))
    }
}

/// Installed extensions with a newer version in the catalog (the main menu's mark).
pub fn updates(cx: &App) -> Vec<String> {
    let Some(g) = get(cx) else { return Vec::new() };
    let g = g.read(cx);
    lua_bridge::plugins(cx).iter().filter(|p| g.update_for(p).is_some()).map(|p| p.name.clone()).collect()
}
