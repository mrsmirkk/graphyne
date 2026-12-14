//! Opening a file, typing, undo and saving.

use gpui::TestAppContext;

use super::{keys, open_project, project};

#[gpui::test]
fn typed_text_is_saved_to_the_file(cx: &mut TestAppContext) {
    let root = project(&[("hello.txt", "world\n")]);
    let file = root.join("hello.txt");
    let (ws, cx) = open_project(cx, root);

    ws.update_in(cx, |ws, window, cx| ws.open_file(file.clone(), None, window, cx));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, cx| ws.active_editor(cx)).expect("an editor for hello.txt");
    editor.read_with(cx, |e, _| {
        assert_eq!(e.path.as_deref(), Some(file.as_path()));
        assert_eq!(e.buffer.text_for_save(), "world\n");
    });

    cx.simulate_input("hello ");
    cx.run_until_parked();
    editor.read_with(cx, |e, _| {
        assert_eq!(e.buffer.text_for_save(), "hello world\n");
        assert!(e.is_dirty());
    });
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "world\n", "nothing written before saving");

    cx.simulate_keystrokes(&keys("mod-s"));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello world\n");
    editor.read_with(cx, |e, _| assert!(!e.is_dirty()));
}

#[gpui::test]
fn undo_and_redo(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "one\n")]);
    let file = root.join("a.txt");
    let (ws, cx) = open_project(cx, root);
    ws.update_in(cx, |ws, window, cx| ws.open_file(file.clone(), None, window, cx));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, cx| ws.active_editor(cx)).unwrap();

    cx.simulate_keystrokes(&keys("mod-end"));
    cx.simulate_input("two");
    cx.run_until_parked();
    editor.read_with(cx, |e, _| assert_eq!(e.buffer.text_for_save(), "one\ntwo"));

    cx.simulate_keystrokes(&keys("mod-z"));
    cx.run_until_parked();
    editor.read_with(cx, |e, _| assert_eq!(e.buffer.text_for_save(), "one\n"));

    cx.simulate_keystrokes(&keys("mod-shift-z"));
    cx.run_until_parked();
    editor.read_with(cx, |e, _| assert_eq!(e.buffer.text_for_save(), "one\ntwo"));
}
