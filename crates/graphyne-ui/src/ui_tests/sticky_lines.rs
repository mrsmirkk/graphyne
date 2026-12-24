//! Sticky lines: the first lines of the scopes the top of the editor is in stay there.

use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point};

use super::{alone, open_project, project, settle};
use crate::editor::Editor;

/// `mod outer` (row 0) > `fn long` (row 1) with 60 lines in it (rows 2..=61), then 40
/// one-line functions.
fn source() -> String {
    let body: String = (0..60).map(|i| format!("        let a{i} = {i};\n")).collect();
    let after: String = (0..40).map(|i| format!("    fn f{i}() {{}}\n")).collect();
    format!("mod outer {{\n    fn long() {{\n{body}    }}\n{after}}}\n")
}

/// Scroll the editor down by `lines`.
fn scroll(editor: &gpui::Entity<Editor>, cx: &mut VisualTestContext, lines: f32) {
    let at = editor.read_with(cx, |e, _| e.line_start_point(e.top_row().unwrap_or(0))).expect("text on screen");
    cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Lines(point(0., -lines)), ..Default::default() });
    settle(cx);
}

#[gpui::test]
fn the_scopes_stay_on_top_and_a_click_goes_to_one(cx: &mut TestAppContext) {
    let _alone = alone();
    let root = project(&[("lib.rs", &source())]);
    let file = root.join("lib.rs");
    let (ws, cx) = open_project(cx, root);
    ws.update_in(cx, |ws, window, cx| ws.open_file(file.clone(), None, window, cx));
    settle(cx);
    let editor = ws.read_with(cx, |ws, cx| ws.active_editor(cx)).expect("an editor for lib.rs");
    assert!(editor.read_with(cx, |e, _| e.sticky_rows()).is_empty(), "nothing sticks at the top of the file");

    // In the middle of `fn long`: it and `mod outer` stay on top.
    scroll(&editor, cx, 20.);
    let top = editor.read_with(cx, |e, _| e.top_row()).expect("a row on top");
    assert!(top > 2 && top < 50, "scrolled into the function (top row {top})");
    editor.read_with(cx, |e, _| assert_eq!(e.sticky_rows(), vec![0, 1]));

    // Turned off in Settings: none.
    cx.update(|_, cx| crate::app_settings::update(cx, |s| s.sticky_lines = false));
    settle(cx);
    assert!(editor.read_with(cx, |e, _| e.sticky_rows()).is_empty(), "off");
    cx.update(|_, cx| crate::app_settings::update(cx, |s| s.sticky_lines = true));
    settle(cx);
    editor.read_with(cx, |e, _| assert_eq!(e.sticky_rows(), vec![0, 1]));

    // A click on `fn long` goes to it: the caret on `fn`, the line right under `mod outer`.
    let at = editor.read_with(cx, |e, _| e.sticky_point(1)).expect("the sticky line is drawn");
    cx.simulate_click(at, Modifiers::none());
    settle(cx);
    editor.read_with(cx, |e, _| {
        assert_eq!(e.selection(), 16..16, "the caret before `fn`");
        assert_eq!(e.top_row(), Some(0), "`fn long` is right below `mod outer`");
    });

    // Past `fn long`'s end: only `mod outer` is left.
    scroll(&editor, cx, 70.);
    editor.read_with(cx, |e, _| assert_eq!(e.sticky_rows(), vec![0], "top row {:?}", e.top_row()));
}
