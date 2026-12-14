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

#[gpui::test]
fn an_edit_is_committed_from_the_git_tab(cx: &mut TestAppContext) {
    let root = project(&[("app.py", "print('hi')\n")]);
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "First"]);
    // The commit made by Graphyne needs an author too: only this repository's config.
    git(&root, &["config", "user.name", "Graphyne Test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);

    let (ws, cx) = open_project(cx, root.clone());
    open_file(&ws, cx, &root.join("app.py"));
    cx.simulate_keystrokes(&keys("mod-end"));
    cx.simulate_input("print('bye')\n");
    settle(cx);

    // Unsaved: the commit saves it first.
    click(cx, "left-Git");
    cx.simulate_keystrokes(&keys("mod-k"));
    settle(cx);
    cx.simulate_input("Git: Commit Changes");
    settle(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    cx.simulate_input("Say bye");
    click(cx, "commit");

    assert_eq!(git(&root, &["log", "-1", "--format=%s"]).trim(), "Say bye");
    assert_eq!(git(&root, &["show", "HEAD:app.py"]), "print('hi')\nprint('bye')\n");
    assert_eq!(git(&root, &["status", "--porcelain"]), "", "nothing left to commit");
}
