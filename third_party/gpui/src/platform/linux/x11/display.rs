use anyhow::Context as _;
use uuid::Uuid;
use x11rb::{
    connection::Connection as _, protocol::randr::ConnectionExt as _, xcb_ffi::XCBConnection,
};

use crate::{Bounds, DisplayId, Pixels, PlatformDisplay, Point, Size, px};

/// Ids of RandR monitors start here, above any X screen index: `BASE + (screen << 8) + n`.
const MONITOR_ID_BASE: u32 = 0x1000;

#[derive(Debug)]
pub(crate) struct X11Display {
    id: DisplayId,
    bounds: Bounds<Pixels>,
    uuid: Uuid,
    primary: bool,
}

impl X11Display {
    /// The whole X screen.
    pub(crate) fn new(
        xcb: &XCBConnection,
        scale_factor: f32,
        x_screen_index: usize,
    ) -> anyhow::Result<Self> {
        let screen = xcb
            .setup()
            .roots
            .get(x_screen_index)
            .with_context(|| format!("No screen found with index {x_screen_index}"))?;
        Ok(Self {
            id: DisplayId(x_screen_index as u32),
            bounds: Bounds {
                origin: Default::default(),
                size: Size {
                    width: px(screen.width_in_pixels as f32 / scale_factor),
                    height: px(screen.height_in_pixels as f32 / scale_factor),
                },
            },
            uuid: Uuid::from_bytes([0; 16]),
            primary: true,
        })
    }

    /// One display per monitor of the screen (RandR 1.5). An X screen spans all the monitors,
    /// so a window sized and centred on the screen straddles them. Empty without RandR 1.5.
    pub(crate) fn monitors(
        xcb: &XCBConnection,
        scale_factor: f32,
        x_screen_index: usize,
    ) -> Vec<Self> {
        let Some(screen) = xcb.setup().roots.get(x_screen_index) else {
            return Vec::new();
        };
        let version = xcb
            .randr_query_version(1, 6)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        if !version.is_some_and(|v| v.major_version > 1 || (v.major_version == 1 && v.minor_version >= 5)) {
            return Vec::new();
        }
        let Some(reply) = xcb
            .randr_get_monitors(screen.root, true)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            return Vec::new();
        };
        reply
            .monitors
            .iter()
            .filter(|m| m.width > 0 && m.height > 0)
            .take(0x100)
            .enumerate()
            .map(|(n, m)| Self {
                id: DisplayId(MONITOR_ID_BASE + ((x_screen_index as u32) << 8) + n as u32),
                bounds: Bounds {
                    origin: Point {
                        x: px(m.x as f32 / scale_factor),
                        y: px(m.y as f32 / scale_factor),
                    },
                    size: Size {
                        width: px(m.width as f32 / scale_factor),
                        height: px(m.height as f32 / scale_factor),
                    },
                },
                // The monitor's name atom ("HDMI-1"): stable while the server runs.
                uuid: Uuid::from_u128(m.name as u128),
                primary: m.primary,
            })
            .collect()
    }

    /// The screen's monitors, or the whole screen when RandR can't tell them apart.
    pub(crate) fn all(xcb: &XCBConnection, scale_factor: f32, x_screen_index: usize) -> Vec<Self> {
        let monitors = Self::monitors(xcb, scale_factor, x_screen_index);
        if monitors.is_empty() {
            Self::new(xcb, scale_factor, x_screen_index).ok().into_iter().collect()
        } else {
            monitors
        }
    }

    /// The primary monitor (else the first one), or the whole screen.
    pub(crate) fn primary(
        xcb: &XCBConnection,
        scale_factor: f32,
        x_screen_index: usize,
    ) -> Option<Self> {
        let mut all = Self::all(xcb, scale_factor, x_screen_index);
        let ix = all.iter().position(|d| d.primary).unwrap_or(0);
        (ix < all.len()).then(|| all.swap_remove(ix))
    }

    /// The X screen a display (a screen or one of its monitors) belongs to.
    pub(crate) fn screen_of(id: DisplayId) -> usize {
        if id.0 >= MONITOR_ID_BASE {
            ((id.0 - MONITOR_ID_BASE) >> 8) as usize
        } else {
            id.0 as usize
        }
    }
}

impl PlatformDisplay for X11Display {
    fn id(&self) -> DisplayId {
        self.id
    }

    fn uuid(&self) -> anyhow::Result<Uuid> {
        Ok(self.uuid)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_ids_name_their_screen() {
        assert_eq!(X11Display::screen_of(DisplayId(0)), 0);
        assert_eq!(X11Display::screen_of(DisplayId(1)), 1);
        assert_eq!(X11Display::screen_of(DisplayId(MONITOR_ID_BASE + 2)), 0);
        assert_eq!(X11Display::screen_of(DisplayId(MONITOR_ID_BASE + (1 << 8) + 3)), 1);
    }
}
