//! What goes to the user's own `git` instead of libgit2: talking to remotes (their credential
//! manager, SSH keys and hooks apply), switching and deleting branches (filters such as Git
//! LFS, post-checkout hooks, git's own safety checks), rolling files back and blame (far
//! faster than libgit2's). All functions block: call them from background executors.

use crate::ChangeKind;
use crate::merge::MergeKind;
use anyhow::{Result, anyhow};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

pub const NO_GIT: &str = "Git isn't installed: get it from git-scm.com to pull, push and switch branches";

/// The `git` program: on PATH, else where Git for Windows installs it.
pub fn git_exe() -> Option<PathBuf> {
    graphyne_core::toolchain::find("git").or_else(|| {
        let mut places = Vec::new();
        for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                places.push(PathBuf::from(dir).join("Git").join("cmd").join("git.exe"));
            }
        }
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            places.push(PathBuf::from(dir).join("Programs").join("Git").join("cmd").join("git.exe"));
        }
        places.into_iter().find(|p| p.is_file())
    })
}

/// Run git in `root`; stdout when it succeeds, git's own message (cleaned up) when not.
fn run(root: &Path, args: &[&str], input: Option<Vec<u8>>) -> Result<String> {
    let git = git_exe().ok_or_else(|| anyhow!(NO_GIT))?;
    let mut cmd = graphyne_core::toolchain::hidden_command(&git.to_string_lossy());
    cmd.current_dir(root)
        .args(args)
        // Never wait for an answer nobody can type: fail instead (the credential manager's
        // own window still appears).
        .env("GIT_TERMINAL_PROMPT", "0")
        // English messages: Graphyne recognises a few of them ("not fully merged").
        .env("LC_ALL", "C")
        // Commit messages are never asked for in an editor (there is none to type in).
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| anyhow!("Couldn't start git: {e}"))?;
    graphyne_core::process::end_with_graphyne(&child);
    // Feed stdin on its own thread: git may fill its stdout pipe before reading all of it.
    let writer = input.and_then(|data| {
        let mut stdin = child.stdin.take()?;
        Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        }))
    });
    let out = child.wait_with_output()?;
    if let Some(w) = writer {
        let _ = w.join();
    }
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    Err(anyhow!(clean_error(&String::from_utf8_lossy(&out.stderr), &stdout)))
}

/// git's message without hints and prefixes, at most a few lines.
fn clean_error(stderr: &str, stdout: &str) -> String {
    // git prints what it fetched on stderr too ("From …", " * branch …"): that isn't the error.
    let noise = |l: &str| {
        l.trim().is_empty()
            || l.starts_with("hint:")
            || l.starts_with("Aborting")
            || l.starts_with("To ")
            || l.starts_with("From ")
            || l.starts_with(" * ")
            || l.starts_with(" + ")
            || l.starts_with("   ")
            || l.starts_with("remote:")
    };
    let pick = |t: &str| -> Vec<String> {
        t.lines()
            .map(|l| l.trim_end())
            .filter(|l| !noise(l))
            .map(|l| l.strip_prefix("error: ").or_else(|| l.strip_prefix("fatal: ")).unwrap_or(l).to_string())
            .collect()
    };
    let mut lines = pick(stderr);
    if lines.is_empty() {
        lines = pick(stdout);
    }
    let text = format!("{stderr}\n{stdout}");
    if text.contains("terminal prompts disabled") || text.contains("could not read Username") {
        return "Git needs your credentials for this remote: sign in once with Git Credential Manager (git push in a terminal)".into();
    }
    if text.contains("[rejected]") && (text.contains("fetch first") || text.contains("non-fast-forward")) {
        return "Push rejected: the remote has commits you don't have yet. Pull first, then push".into();
    }
    if text.contains("CONFLICT") {
        return "Stopped on conflicts: resolve the files marked C in the Git tab".into();
    }
    let joined = lines.iter().take(4).map(|l| l.trim()).collect::<Vec<_>>().join(" ");
    if joined.is_empty() { "git failed".into() } else { joined }
}

/// `git fetch --all --prune`.
pub fn fetch(root: &Path) -> Result<String> {
    run(root, &["fetch", "--all", "--prune"], None)?;
    Ok("Fetched".into())
}

/// `git pull` with the user's settings (merge or rebase); a one-line summary. Where nothing
/// says how to join branches that went apart, they are merged (git itself would refuse).
pub fn pull(root: &Path) -> Result<String> {
    let mut args = vec!["pull", "--no-edit"];
    if run(root, &["config", "--get", "pull.rebase"], None).is_err() {
        args.push("--no-rebase");
    }
    match run(root, &args, None) {
        Ok(out) if out.contains("Already up to date") || out.contains("Current branch") && out.contains("is up to date") => Ok("Already up to date".into()),
        Ok(out) => {
            // " 3 files changed, 10 insertions(+), 2 deletions(-)"
            let stat = out.lines().rev().find(|l| l.contains("changed")).map(|l| l.trim().to_string());
            Ok(stat.map(|s| format!("Pulled: {s}")).unwrap_or_else(|| "Pulled".into()))
        }
        // The repository says best whether it stopped on conflicts.
        Err(_) if crate::merge::merge_info(root).is_some() => Err(anyhow!("Pull stopped on conflicts: click the files marked C in the Git tab to resolve them")),
        Err(e) => Err(e),
    }
}

/// `git push`; a branch without an upstream is pushed to `remote` and tracks it from then on.
pub fn push(root: &Path, upstream: bool, remote: &str) -> Result<String> {
    if upstream {
        run(root, &["push"], None)?;
    } else {
        run(root, &["push", "--set-upstream", remote, "HEAD"], None)?;
    }
    Ok("Pushed".into())
}

/// Switch to a local branch, or to a remote one ("origin/feature"): its local branch, made
/// and tracking it the first time.
pub fn switch(root: &Path, name: &str, remote: bool) -> Result<()> {
    if remote {
        let local = name.split_once('/').map(|(_, b)| b).unwrap_or(name);
        if run(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{local}")], None).is_ok() {
            run(root, &["switch", local], None)?;
        } else {
            run(root, &["switch", "--track", name], None)?;
        }
    } else {
        run(root, &["switch", name], None)?;
    }
    Ok(())
}

/// A new branch at HEAD, switched to.
pub fn create_branch(root: &Path, name: &str) -> Result<()> {
    run(root, &["switch", "-c", name.trim()], None)?;
    Ok(())
}

/// Delete a local branch. Without `force` git refuses one whose commits are nowhere else:
/// see [`is_not_merged`].
pub fn delete_branch(root: &Path, name: &str, force: bool) -> Result<()> {
    run(root, &["branch", if force { "-D" } else { "-d" }, name], None)?;
    Ok(())
}

/// The error of [`delete_branch`] that a forced delete would get past.
pub fn is_not_merged(e: &anyhow::Error) -> bool {
    e.to_string().contains("not fully merged")
}

/// Undo the local changes of files: tracked ones go back to HEAD, new ones (untracked or
/// only added) are unstaged and moved to the Recycle Bin.
pub fn rollback(root: &Path, files: &[(String, ChangeKind)]) -> Result<()> {
    let list = |kinds: &[ChangeKind]| -> Vec<u8> {
        let mut out = Vec::new();
        for (rel, _) in files.iter().filter(|(_, k)| kinds.contains(k)) {
            out.extend_from_slice(rel.as_bytes());
            out.push(0);
        }
        out
    };
    let tracked = list(&[ChangeKind::Modified, ChangeKind::Deleted, ChangeKind::Renamed, ChangeKind::Conflicted]);
    if !tracked.is_empty() {
        run(root, &["restore", "--source=HEAD", "--staged", "--worktree", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(tracked))?;
    }
    let added = list(&[ChangeKind::Added]);
    if !added.is_empty() {
        run(root, &["restore", "--staged", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(added))?;
    }
    for (rel, _) in files.iter().filter(|(_, k)| matches!(k, ChangeKind::Added | ChangeKind::Untracked)) {
        let path = root.join(rel);
        if path.exists() {
            graphyne_core::fs_ops::move_to_trash(&path).map_err(|e| anyhow!("Couldn't move {rel} to the Recycle Bin: {e}"))?;
        }
    }
    Ok(())
}

/// Write a conflicted file's resolved text (`None`: the file goes) and mark it resolved.
pub fn resolve(root: &Path, rel_path: &str, contents: Option<&[u8]>) -> Result<()> {
    match contents {
        Some(data) => {
            std::fs::write(root.join(rel_path), data).map_err(|e| anyhow!("Couldn't write {rel_path}: {e}"))?;
            run(root, &["add", "--", rel_path], None)?;
        }
        None => {
            run(root, &["rm", "-q", "--", rel_path], None)?;
        }
    }
    Ok(())
}

/// Finish what stopped on conflicts once they are resolved: commit the merge (with
/// `message`, else git's prepared one), or let the rebase / cherry-pick / revert go on.
/// `files` (the ones that had conflicts) are staged again first: edits made after resolving
/// go in too.
pub fn continue_merge(root: &Path, kind: MergeKind, message: Option<&str>, files: &[String]) -> Result<String> {
    let existing: Vec<u8> = files.iter().filter(|f| root.join(f).exists()).flat_map(|f| f.bytes().chain([0])).collect();
    if !existing.is_empty() {
        run(root, &["add", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(existing))?;
    }
    let stopped_again = |e: anyhow::Error| {
        let conflicts = crate::status(root).map(|s| s.iter().any(|c| c.kind == ChangeKind::Conflicted)).unwrap_or(false);
        if conflicts { anyhow!("The next commit has conflicts too: resolve them and continue") } else { e }
    };
    match kind {
        MergeKind::Merge => {
            match message.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) => run(root, &["commit", "-q", "-m", m], None)?,
                None => run(root, &["commit", "-q", "--no-edit"], None)?,
            };
            Ok("Merge committed".into())
        }
        MergeKind::Rebase => match run(root, &["rebase", "--continue"], None) {
            Ok(_) => Ok("Rebase continued".into()),
            // Nothing of this commit is left once resolved: git wants it skipped.
            Err(e) if e.to_string().contains("No changes") || e.to_string().contains("nothing to commit") => {
                run(root, &["rebase", "--skip"], None).map_err(stopped_again)?;
                Ok("Skipped a commit with nothing left to apply".into())
            }
            Err(e) => Err(stopped_again(e)),
        },
        MergeKind::CherryPick => run(root, &["cherry-pick", "--continue"], None).map(|_| "Cherry-pick continued".into()).map_err(stopped_again),
        MergeKind::Revert => run(root, &["revert", "--continue"], None).map(|_| "Revert continued".into()).map_err(stopped_again),
    }
}

/// Give up the operation and go back to where the branch was before it.
pub fn abort_merge(root: &Path, kind: MergeKind) -> Result<String> {
    let cmd = match kind {
        MergeKind::Merge => "merge",
        MergeKind::Rebase => "rebase",
        MergeKind::CherryPick => "cherry-pick",
        MergeKind::Revert => "revert",
    };
    run(root, &[cmd, "--abort"], None)?;
    Ok(format!("{} aborted", kind.noun()))
}

/// One commit of a blame.
#[derive(Clone, Debug, PartialEq)]
pub struct BlameCommit {
    pub id: String,
    pub author: String,
    /// Unix seconds.
    pub time: i64,
    pub summary: String,
}

impl BlameCommit {
    /// Lines changed in the editor and not committed yet.
    pub fn is_uncommitted(&self) -> bool {
        self.id.bytes().all(|b| b == b'0')
    }
}

/// Who last changed each line of `contents` (the file as it is in the editor, at `rel_path`):
/// one entry per line.
pub fn blame(root: &Path, rel_path: &str, contents: &str) -> Result<Vec<Arc<BlameCommit>>> {
    let out = run(root, &["blame", "--porcelain", "--contents", "-", "--", rel_path], Some(contents.as_bytes().to_vec())).map_err(|e| {
        if e.to_string().contains("no such path") { anyhow!("{rel_path} isn't committed yet") } else { e }
    })?;
    Ok(parse_blame(&out))
}

/// `git blame --porcelain` output to one commit per line.
pub(crate) fn parse_blame(out: &str) -> Vec<Arc<BlameCommit>> {
    let mut commits: std::collections::HashMap<String, BlameCommit> = Default::default();
    let mut order: Vec<(usize, String)> = Vec::new();
    let mut current: Option<String> = None;
    for line in out.lines() {
        if line.starts_with('\t') {
            continue;
        }
        let mut parts = line.split(' ');
        let first = parts.next().unwrap_or("");
        if first.len() == 40 && first.bytes().all(|b| b.is_ascii_hexdigit()) {
            // "<sha> <line in the original> <line in the result> [<lines in this group>]"
            let final_line: usize = parts.nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
            commits.entry(first.to_string()).or_insert_with(|| BlameCommit { id: first.to_string(), author: String::new(), time: 0, summary: String::new() });
            order.push((final_line, first.to_string()));
            current = Some(first.to_string());
            continue;
        }
        let Some(c) = current.as_ref().and_then(|id| commits.get_mut(id)) else { continue };
        let value = line.split_once(' ').map(|(_, v)| v).unwrap_or("");
        match first {
            "author" => c.author = value.to_string(),
            "author-time" => c.time = value.parse().unwrap_or(0),
            "summary" => c.summary = value.to_string(),
            _ => {}
        }
    }
    let shared: std::collections::HashMap<String, Arc<BlameCommit>> = commits.into_iter().map(|(k, v)| (k, Arc::new(v))).collect();
    order.sort_by_key(|(line, _)| *line);
    order.into_iter().filter_map(|(_, id)| shared.get(&id).cloned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_blame() {
        let out = "\
1111111111111111111111111111111111111111 1 1 2
author Ann
author-mail <ann@example.com>
author-time 1700000000
summary First
filename a.txt
\tone
1111111111111111111111111111111111111111 2 2
\ttwo
0000000000000000000000000000000000000000 3 3 1
author Not Committed Yet
author-time 1800000000
summary Version of a.txt from a.txt
filename a.txt
\tthree
";
        let lines = parse_blame(out);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].author, "Ann");
        assert_eq!(lines[1].summary, "First");
        assert!(Arc::ptr_eq(&lines[0], &lines[1]));
        assert!(lines[2].is_uncommitted());
        assert!(!lines[0].is_uncommitted());
    }

    /// Push, pull, branches, rollback and blame with the real `git`, between two clones of a
    /// bare repository in a temporary folder (skipped where git isn't installed).
    #[test]
    fn remote_round_trip() {
        if git_exe().is_none() {
            return;
        }
        let base = std::env::temp_dir().join(format!("graphyne-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let git = |dir: &Path, args: &[&str]| run(dir, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        git(&base, &["init", "--bare", "-b", "main", "origin.git"]);
        let (a, b) = (base.join("a"), base.join("b"));
        for dir in [&a, &b] {
            git(&base, &["clone", "-q", "origin.git", dir.file_name().unwrap().to_str().unwrap()]);
            git(dir, &["config", "user.name", "Test"]);
            git(dir, &["config", "user.email", "test@example.com"]);
            git(dir, &["config", "core.autocrlf", "false"]);
        }
        // A: first commit, pushed without an upstream yet.
        std::fs::write(a.join("f.txt"), "one\ntwo\n").unwrap();
        crate::commit_paths(&a, &["f.txt".into()], "First").unwrap();
        let info = crate::discover(&a).unwrap();
        assert_eq!((info.upstream.as_deref(), info.remote.as_deref()), (None, Some("origin")));
        push(&a, false, "origin").unwrap();
        let info = crate::discover(&a).unwrap();
        assert_eq!((info.upstream.as_deref(), info.ahead, info.behind), (Some("origin/main"), 0, 0));

        // B: pull it, commit, push; A sees it after a fetch, then pulls.
        assert!(pull(&b).unwrap().starts_with("Pulled"));
        std::fs::write(b.join("f.txt"), "one\nTWO\n").unwrap();
        crate::commit_paths(&b, &["f.txt".into()], "Second").unwrap();
        assert_eq!(crate::discover(&b).unwrap().ahead, 1);
        push(&b, true, "origin").unwrap();
        fetch(&a).unwrap();
        assert_eq!(crate::discover(&a).unwrap().behind, 1);
        assert_eq!(pull(&a).unwrap(), "Pulled: 1 file changed, 1 insertion(+), 1 deletion(-)");
        assert_eq!(pull(&a).unwrap(), "Already up to date");

        // A diverges from the remote: the push is rejected with a readable message.
        std::fs::write(b.join("g.txt"), "g\n").unwrap();
        crate::commit_paths(&b, &["g.txt".into()], "Third").unwrap();
        push(&b, true, "origin").unwrap();
        std::fs::write(a.join("h.txt"), "h\n").unwrap();
        crate::commit_paths(&a, &["h.txt".into()], "Fourth").unwrap();
        assert!(push(&a, true, "origin").unwrap_err().to_string().starts_with("Push rejected"));
        pull(&a).unwrap();
        push(&a, true, "origin").unwrap();

        // Branches: create, list, switch to a remote one, delete (unmerged needs force).
        create_branch(&a, "feature").unwrap();
        std::fs::write(a.join("k.txt"), "k\n").unwrap();
        crate::commit_paths(&a, &["k.txt".into()], "Feature").unwrap();
        push(&a, false, "origin").unwrap();
        switch(&a, "main", false).unwrap();
        let names: Vec<(String, bool, bool)> = crate::branches(&a).unwrap().into_iter().map(|b| (b.name, b.remote, b.current)).collect();
        assert_eq!(names[0], ("main".into(), false, true));
        assert!(names.contains(&("feature".into(), false, false)));
        assert!(names.contains(&("origin/feature".into(), true, false)));
        fetch(&b).unwrap();
        switch(&b, "origin/feature", true).unwrap();
        assert_eq!(crate::discover(&b).unwrap().branch, "feature");
        assert_eq!(crate::discover(&b).unwrap().upstream.as_deref(), Some("origin/feature"));
        switch(&b, "main", false).unwrap();
        create_branch(&b, "local-only").unwrap();
        std::fs::write(b.join("m.txt"), "m\n").unwrap();
        crate::commit_paths(&b, &["m.txt".into()], "Local").unwrap();
        switch(&b, "main", false).unwrap();
        assert!(is_not_merged(&delete_branch(&b, "local-only", false).unwrap_err()));
        delete_branch(&b, "local-only", true).unwrap();

        // A conflict: both change the same line; A's pull stops, A resolves and commits.
        pull(&b).unwrap();
        std::fs::write(b.join("f.txt"), "one\nfrom b\n").unwrap();
        crate::commit_paths(&b, &["f.txt".into()], "B's line").unwrap();
        push(&b, true, "origin").unwrap();
        std::fs::write(a.join("f.txt"), "one\nfrom a\n").unwrap();
        crate::commit_paths(&a, &["f.txt".into()], "A's line").unwrap();
        assert!(pull(&a).unwrap_err().to_string().starts_with("Pull stopped on conflicts"));
        let info = crate::merge::merge_info(&a).unwrap();
        assert_eq!(info.kind, MergeKind::Merge);
        let sides = crate::merge::conflict_sides(&a, "f.txt").unwrap();
        let (base, ours, theirs) = (sides.base.unwrap(), sides.ours.unwrap(), sides.theirs.unwrap());
        assert_eq!((ours.as_str(), theirs.as_str()), ("one\nfrom a\n", "one\nfrom b\n"));
        let chunks = crate::merge::chunks(&base, &ours, &theirs);
        let picks: Vec<_> = chunks.iter().map(|c| (c.kind == crate::merge::ChunkKind::Conflict).then_some(crate::merge::Pick::OursThenTheirs)).collect();
        let merged = crate::merge::merged_text(&base, &ours, &theirs, &chunks, &picks, ("a", "b"));
        resolve(&a, "f.txt", Some(merged.as_bytes())).unwrap();
        assert!(crate::status(&a).unwrap().iter().all(|c| c.kind != ChangeKind::Conflicted));
        assert_eq!(continue_merge(&a, MergeKind::Merge, None, &["f.txt".into()]).unwrap(), "Merge committed");
        assert!(crate::merge::merge_info(&a).is_none());
        assert_eq!(std::fs::read_to_string(a.join("f.txt")).unwrap(), "one\nfrom a\nfrom b\n");
        push(&a, true, "origin").unwrap();
        // And an abort: B's next pull conflicts and is given up.
        std::fs::write(b.join("f.txt"), "one\nb again\n").unwrap();
        crate::commit_paths(&b, &["f.txt".into()], "B again").unwrap();
        assert!(pull(&b).is_err());
        assert_eq!(abort_merge(&b, MergeKind::Merge).unwrap(), "Merge aborted");
        assert!(crate::merge::merge_info(&b).is_none());
        assert_eq!(std::fs::read_to_string(b.join("f.txt")).unwrap(), "one\nb again\n");

        // Rollback: a modified file goes back to HEAD, a new one to the Recycle Bin.
        std::fs::write(a.join("f.txt"), "changed\n").unwrap();
        rollback(&a, &[("f.txt".into(), ChangeKind::Modified)]).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("f.txt")).unwrap(), "one\nfrom a\nfrom b\n");

        // Blame of the text in the editor: an edited line is not committed yet.
        let lines = blame(&a, "f.txt", "one\nfrom a\nthree\n").unwrap();
        assert_eq!(lines.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>()[..2], ["First", "A's line"]);
        assert!(lines[2].is_uncommitted());
        assert!(blame(&a, "nope.txt", "x\n").unwrap_err().to_string().contains("isn't committed"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn errors_read_well() {
        let rejected = " ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to 'x'\nhint: Updates were rejected";
        assert!(clean_error(rejected, "").starts_with("Push rejected"));
        assert_eq!(clean_error("error: pathspec 'x' did not match\nhint: try this\n", ""), "pathspec 'x' did not match");
    }
}
