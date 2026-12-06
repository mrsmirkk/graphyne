//! Windows that Graphyne frames itself. On Windows the system still does the work: it asks
//! the title bar and the caption buttons through hit-testing (`window_control_area`). On Linux,
//! when the desktop leaves the frame to the application (GNOME on Wayland, X11 with a
//! compositor), Graphyne also moves the window from its title bar, maximizes it on a double
//! click, shows the window menu on a right click and resizes it from its edges. When the desktop
//! draws its own frame, Graphyne leaves the caption buttons to it.

use gpui::prelude::*;
use gpui::{AnyElement, CursorStyle, Decorations, Div, MouseButton, ResizeEdge, Stateful, Window, WindowControlArea, div, px};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether Graphyne draws the minimize / maximize / close buttons itself.
pub fn own_controls(window: &Window) -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    cfg!(windows) || matches!(window.window_decorations(), Decorations::Client { .. })
}

/// A press on the title bar that may turn into a move once the pointer goes somewhere (the
/// pointer is grabbed by the desktop then, so a double click must stay possible until it moves).
static MOVE_ARMED: AtomicBool = AtomicBool::new(false);

/// The title bar's own gestures, for an element that is the window's title bar.
pub trait TitleBar: Sized {
    fn title_bar_drag(self) -> Self;
}

impl TitleBar for Stateful<Div> {
    fn title_bar_drag(self) -> Self {
        let bar = self.window_control_area(WindowControlArea::Drag);
        if cfg!(any(windows, target_os = "macos")) {
            return bar;
        }
        bar.on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count >= 2 {
                MOVE_ARMED.store(false, Ordering::Relaxed);
                window.zoom_window();
            } else {
                MOVE_ARMED.store(true, Ordering::Relaxed);
            }
        })
        .on_mouse_move(|e, window, _| {
            if e.pressed_button == Some(MouseButton::Left) && MOVE_ARMED.swap(false, Ordering::Relaxed) {
                window.start_window_move();
            }
        })
        .on_mouse_up(MouseButton::Left, |_, _, _| MOVE_ARMED.store(false, Ordering::Relaxed))
        .on_mouse_down(MouseButton::Right, |e, window, _| window.show_window_menu(e.position))
    }
}

/// How far from a window edge a press resizes the window.
const GRIP: f32 = 5.;

/// `content` with resize grips along the window's edges when the window has no system frame.
pub fn frame(content: impl IntoElement, window: &Window) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else { return content.into_any_element() };
    if cfg!(any(windows, target_os = "macos")) || window.is_maximized() || window.is_fullscreen() {
        return content.into_any_element();
    }
    let grip = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .id(id)
            .absolute()
            .occlude()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
    };
    let (g, corner) = (px(GRIP), px(GRIP * 2.));
    let mut root = div().relative().size_full().child(content);
    if !tiling.top {
        root = root.child(grip("grip-top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(corner).right(corner).h(g));
    }
    if !tiling.bottom {
        root = root.child(grip("grip-bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(corner).right(corner).h(g));
    }
    if !tiling.left {
        root = root.child(grip("grip-left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(corner).bottom(corner).w(g));
    }
    if !tiling.right {
        root = root.child(grip("grip-right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(corner).bottom(corner).w(g));
    }
    if !(tiling.top || tiling.left) {
        root = root.child(grip("grip-tl", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(corner));
    }
    if !(tiling.top || tiling.right) {
        root = root.child(grip("grip-tr", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(corner));
    }
    if !(tiling.bottom || tiling.left) {
        root = root.child(grip("grip-bl", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(corner));
    }
    if !(tiling.bottom || tiling.right) {
        root = root.child(grip("grip-br", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(corner));
    }
    root.into_any_element()
}
