//! Committing from the Git tab.

use std::path::Path;
use std::process::Command;

use gpui::TestAppContext;

use super::{click, keys, open_file, open_project, project, settle};

/// `git` in `dir` with a fixed author, no user or system config.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=Graphyne Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository with one commit, its author set (only in this repository's config).
fn repo() -> std::path::PathBuf {
    let root = project(&[("app.py", "print('hi')\n")]);
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "First"]);
    git(&root, &["config", "user.name", "Graphyne Test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    root
}

/// Edit app.py (left unsaved), then Git: Commit Changes and type `message` in its field.
fn edit_and_write_message(ws: &gpui::Entity<crate::workspace::Workspace>, cx: &mut gpui::VisualTestContext, root: &std::path::Path, message: &str) {
    open_file(ws, cx, &root.join("app.py"));
    cx.simulate_keystrokes(&keys("mod-end"));
    cx.simulate_input("print('bye')\n");
    settle(cx);
    click(cx, "left-Git");
    cx.simulate_keystrokes(&keys("mod-k"));
    settle(cx);
    cx.simulate_input("Git: Commit Changes");
    settle(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    cx.simulate_input(message);
}

fn assert_committed(root: &std::path::Path, message: &str) {
    assert_eq!(git(root, &["log", "-1", "--format=%s"]).trim(), message);
    // Unsaved before: the commit saved it first.
    assert_eq!(git(root, &["show", "HEAD:app.py"]), "print('hi')\nprint('bye')\n");
    assert_eq!(git(root, &["status", "--porcelain"]), "", "nothing left to commit");
}

#[gpui::test]
fn an_edit_is_committed_from_the_git_tab(cx: &mut TestAppContext) {
    let root = repo();
    let (ws, cx) = open_project(cx, root.clone());
    edit_and_write_message(&ws, cx, &root, "Say bye");
    click(cx, "commit");
    assert_committed(&root, "Say bye");
}

#[gpui::test]
fn ctrl_enter_in_the_message_commits(cx: &mut TestAppContext) {
    let root = repo();
    let (ws, cx) = open_project(cx, root.clone());
    edit_and_write_message(&ws, cx, &root, "From the keyboard");
    cx.simulate_keystrokes(&keys("mod-enter"));
    settle(cx);
    assert_committed(&root, "From the keyboard");
}
