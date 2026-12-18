//! The editor's menu: right-click in the text.

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

use super::{click, open_project, project, settle};
use crate::editor::Editor;

/// Right-click at the start of line `row`.
fn right_click_line(editor: &gpui::Entity<Editor>, cx: &mut VisualTestContext, row: usize) {
    let at = editor.read_with(cx, |e, _| e.line_start_point(row)).expect("the line is on screen");
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    settle(cx);
}

#[gpui::test]
fn the_menu_cuts_pastes_and_moves_the_caret(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "alpha\nbeta\n")]);
    let file = root.join("a.txt");
    let (ws, cx) = open_project(cx, root);
    ws.update_in(cx, |ws, window, cx| ws.open_file(file.clone(), None, window, cx));
    settle(cx);
    let editor = ws.read_with(cx, |ws, cx| ws.active_editor(cx)).expect("an editor for a.txt");

    // Outside the selection the caret goes where the click was: line 2.
    right_click_line(&editor, cx, 1);
    assert!(editor.read_with(cx, |e, _| e.context_menu_open()), "the menu is open");
    assert!(cx.debug_bounds("editor-menu-cut").is_some(), "and drawn");
    editor.read_with(cx, |e, _| assert_eq!(e.selection(), 6..6));
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(!editor.read_with(cx, |e, _| e.context_menu_open()), "Escape closes it");

    // Select All, then right-click inside the selection: it stays, and Cut takes it all.
    right_click_line(&editor, cx, 0);
    click(cx, "editor-menu-select-all");
    right_click_line(&editor, cx, 0);
    editor.read_with(cx, |e, _| assert_eq!(e.selection(), 0..11, "the selection is kept"));
    click(cx, "editor-menu-cut");
    editor.read_with(cx, |e, _| assert_eq!(e.buffer.text_for_save(), ""));
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("alpha\nbeta\n"));
    assert!(!editor.read_with(cx, |e, _| e.context_menu_open()), "an item closes the menu");

    // Paste puts it back.
    right_click_line(&editor, cx, 0);
    click(cx, "editor-menu-paste");
    editor.read_with(cx, |e, _| assert_eq!(e.buffer.text_for_save(), "alpha\nbeta\n"));
}
