//! The Settings tab: changes apply at once and are saved to `settings.json`; a saved keymap
//! change is in force in the next window. These tests run [`alone`]: settings are global.

use gpui::TestAppContext;
use graphyne_core::settings::Settings;

use super::{active_text, alone, click, keys, open_file, open_project, project, settle};

#[gpui::test]
fn theme_and_font_size_apply_and_are_saved(cx: &mut TestAppContext) {
    let _alone = alone();
    let root = project(&[("a.txt", "a\n")]);
    let (_ws, cx) = open_project(cx, root);
    assert!(!crate::theme::is_light(), "Graphyne Dark to start with");
    let size = crate::theme::code_size();

    cx.simulate_keystrokes(&keys("mod-,"));
    settle(cx);
    click(cx, "settings-theme-1");
    assert!(crate::theme::is_light(), "Graphyne Light at once");
    click(cx, "settings-editor-size-inc");
    click(cx, "settings-editor-size-inc");
    assert_eq!(crate::theme::code_size(), size + 1.0);

    let saved = graphyne_core::settings::load();
    assert_eq!(saved.theme, crate::theme::GRAPHYNE_LIGHT);
    assert_eq!(saved.editor_font_size, size + 1.0);
}

#[gpui::test]
fn autosave_saves_after_typing_until_it_is_turned_off(cx: &mut TestAppContext) {
    let _alone = alone();
    let root = project(&[("a.txt", "one\n")]);
    let file = root.join("a.txt");
    let (ws, cx) = open_project(cx, root);
    open_file(&ws, cx, &file);

    // On by default: saved half a second after the last key.
    cx.simulate_input("1");
    settle(cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1one\n");

    cx.simulate_keystrokes(&keys("mod-,"));
    // The terminal panel covers the lower part of the page.
    cx.simulate_keystrokes(&keys("mod-j"));
    settle(cx);
    click(cx, "settings-autosave");
    assert!(!graphyne_core::settings::load().autosave, "saved as off");

    open_file(&ws, cx, &file);
    cx.simulate_input("2");
    settle(cx);
    assert_eq!(active_text(&ws, cx), "12one\n");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1one\n", "not saved by itself any more");
    cx.simulate_keystrokes(&keys("mod-s"));
    settle(cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "12one\n");
}

#[gpui::test]
fn a_changed_shortcut_works_and_the_old_one_does_not(cx: &mut TestAppContext) {
    let _alone = alone();
    let mut settings = Settings { autosave: false, ..Settings::default() };
    crate::keymap::set_keys(&mut settings, "save", vec!["alt-shift-y".into()]);
    graphyne_core::settings::save(&settings).unwrap();

    let root = project(&[("a.txt", "x\n")]);
    let file = root.join("a.txt");
    let (ws, cx) = open_project(cx, root);
    open_file(&ws, cx, &file);
    cx.simulate_input("y");
    cx.simulate_keystrokes(&keys("mod-s"));
    settle(cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x\n", "Ctrl+S no longer saves");

    cx.simulate_keystrokes("alt-shift-y");
    settle(cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "yx\n");
}
