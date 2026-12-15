//! Run: the chosen run configuration starts in a terminal tab of its own.

use gpui::TestAppContext;
use graphyne_core::session::ProjectState;

use super::{init, settle, wait_until};
use crate::workspace::Workspace;

#[gpui::test]
fn a_run_configuration_runs_its_command_in_a_terminal_tab(cx: &mut TestAppContext) {
    let root = super::project(&[(
        ".graphyne/run.json",
        r#"{ "configurations": [ { "name": "Greet", "command": "echo graphyne-run-ok" } ] }"#,
    )]);
    init(cx);
    // The configuration chosen in the Run menu last time.
    let state = ProjectState { root: root.clone(), run_config: Some("Greet".into()), ..ProjectState::default() };
    let (ws, cx) = cx.add_window_view(|window, cx| Workspace::new(root, Some(state), window, cx));
    settle(cx);

    cx.simulate_keystrokes("shift-f10");
    let terminal = ws.read_with(cx, |ws, _| ws.terminal_panel());
    wait_until(cx, "the command's output", |cx| {
        // The command line itself is echoed too: the output is the line that is only the word.
        terminal.read_with(cx, |t, cx| t.active_text(cx)).is_some_and(|(_, text)| text.lines().any(|l| l.trim() == "graphyne-run-ok"))
    });
    let (title, _) = terminal.read_with(cx, |t, cx| t.active_text(cx)).unwrap();
    assert_eq!(title, "Greet", "in a tab named after the configuration");

    terminal.update(cx, |t, cx| t.close_all(cx));
    settle(cx);
}
