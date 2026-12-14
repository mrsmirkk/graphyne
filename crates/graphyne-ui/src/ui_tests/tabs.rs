//! Editor tabs: switching, closing, the split.

use gpui::TestAppContext;

use super::{active_path, keys, open_file, open_project, project, settle};

#[gpui::test]
fn tabs_switch_and_close(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")]);
    let (ws, cx) = open_project(cx, root.clone());
    for name in ["a.txt", "b.txt", "c.txt"] {
        open_file(&ws, cx, &root.join(name));
    }
    assert_eq!(active_path(&ws, cx), Some(root.join("c.txt")));

    // Next Tab goes round to the first.
    cx.simulate_keystrokes(&keys("mod-tab"));
    settle(cx);
    assert_eq!(active_path(&ws, cx), Some(root.join("a.txt")));

    cx.simulate_keystrokes(&keys("mod-f4"));
    settle(cx);
    let open: Vec<_> = ws.read_with(cx, |ws, cx| ws.editors(cx).iter().filter_map(|e| e.read(cx).path.clone()).collect());
    assert_eq!(open, vec![root.join("b.txt"), root.join("c.txt")]);
}

#[gpui::test]
fn a_tab_moves_to_the_other_half(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let (ws, cx) = open_project(cx, root.clone());
    open_file(&ws, cx, &root.join("a.txt"));
    open_file(&ws, cx, &root.join("b.txt"));

    cx.simulate_keystrokes(&keys("mod-\\"));
    settle(cx);
    // b.txt is now on the right and has the focus; a.txt stays on the left.
    assert_eq!(active_path(&ws, cx), Some(root.join("b.txt")));
    let halves = ws.read_with(cx, |ws, cx| ws.half_lengths(cx));
    assert_eq!(halves, [1, 1]);
}
