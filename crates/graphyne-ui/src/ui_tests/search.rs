//! Search Everywhere, Find in Files and Replace in Files.

use gpui::TestAppContext;

use super::{active_path, active_text, click, keys, open_file, open_project, project, settle};

#[gpui::test]
fn search_everywhere_opens_a_file(cx: &mut TestAppContext) {
    let root = project(&[("src/main.rs", "fn main() {}\n"), ("src/parser.rs", "pub fn parse() {}\n"), ("README.md", "# Demo\n")]);
    let (ws, cx) = open_project(cx, root.clone());

    cx.simulate_keystrokes(&keys("mod-k"));
    settle(cx);
    cx.simulate_input("parser");
    settle(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(active_path(&ws, cx), Some(root.join("src").join("parser.rs")));
}

#[gpui::test]
fn find_in_files_goes_to_the_match(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "nothing here\n"), ("b.txt", "one\ntwo needle\n")]);
    let (ws, cx) = open_project(cx, root.clone());

    cx.simulate_keystrokes(&keys("mod-shift-f"));
    settle(cx);
    cx.simulate_input("needle");
    settle(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(active_path(&ws, cx), Some(root.join("b.txt")));
}

#[gpui::test]
fn replace_in_files_changes_open_and_closed_files(cx: &mut TestAppContext) {
    let root = project(&[("open.txt", "old name\n"), ("closed.txt", "the old one\nold again\n"), ("other.txt", "nothing\n")]);
    let (ws, cx) = open_project(cx, root.clone());
    open_file(&ws, cx, &root.join("open.txt"));

    // The word at the caret becomes the query; the focus goes to the replacement.
    cx.simulate_keystrokes(&keys("mod-home"));
    cx.simulate_keystrokes(&keys("mod-shift-right"));
    cx.simulate_keystrokes(&keys("mod-shift-r"));
    settle(cx);
    cx.simulate_input("new");
    settle(cx);
    click(cx, "find-replace-all");

    assert_eq!(active_text(&ws, cx), "new name\n", "the open file, in its editor");
    assert_eq!(std::fs::read_to_string(root.join("closed.txt")).unwrap(), "the new one\nnew again\n");
    assert_eq!(std::fs::read_to_string(root.join("other.txt")).unwrap(), "nothing\n");
}
