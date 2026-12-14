//! New files from the project tree, and a project window coming back as it was left.

use gpui::TestAppContext;

use super::{active_path, active_text, keys, open_file, open_project, project, settle};
use crate::workspace::Workspace;

#[gpui::test]
fn new_file_is_named_in_the_tree_and_opened(cx: &mut TestAppContext) {
    let root = project(&[("src/main.rs", "fn main() {}\n")]);
    let (ws, cx) = open_project(cx, root.clone());

    cx.simulate_keystrokes("alt-insert");
    settle(cx);
    cx.simulate_input("notes.md");
    cx.simulate_keystrokes("enter");
    settle(cx);

    let file = root.join("notes.md");
    assert!(file.is_file(), "notes.md made in the project");
    let tabs: Vec<_> = ws.read_with(cx, |ws, cx| ws.editors(cx).iter().map(|e| e.read(cx).path.clone()).collect());
    let notes = ws.read_with(cx, |ws, _| ws.notification_texts());
    assert_eq!(active_path(&ws, cx).as_deref(), Some(file.as_path()), "and opened (tabs {tabs:?}, notifications {notes:?})");
    cx.simulate_input("# Notes");
    cx.simulate_keystrokes(&keys("mod-s"));
    settle(cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes");
}

#[gpui::test]
fn a_project_window_comes_back_with_its_tabs(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "first\n"), ("b.txt", "second\n")]);
    let (ws, vcx) = open_project(cx, root.clone());
    open_file(&ws, vcx, &root.join("a.txt"));
    open_file(&ws, vcx, &root.join("b.txt"));
    let state = ws.update_in(vcx, |ws, window, cx| ws.project_state(window, cx));

    // The same project in a new window, with what the session saved.
    let (ws, vcx) = cx.add_window_view(|window, cx| Workspace::new(root.clone(), Some(state), window, cx));
    settle(vcx);
    let open: Vec<_> = ws.read_with(vcx, |ws, cx| ws.editors(cx).iter().filter_map(|e| e.read(cx).path.clone()).collect());
    assert_eq!(open, vec![root.join("a.txt"), root.join("b.txt")]);
    assert_eq!(active_path(&ws, vcx), Some(root.join("b.txt")), "the active tab too");
    assert_eq!(active_text(&ws, vcx), "second\n");
}
