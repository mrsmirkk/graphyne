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
    run_with(root, args, input, &[])
}

/// [`run`] with more environment variables.
fn run_with(root: &Path, args: &[&str], input: Option<Vec<u8>>, env: &[(&str, &str)]) -> Result<String> {
    let git = git_exe().ok_or_else(|| anyhow!(NO_GIT))?;
    let mut cmd = graphyne_core::toolchain::hidden_command(&git.to_string_lossy());
    cmd.envs(env.iter().copied());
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
        return if cfg!(windows) {
            "Git needs your credentials for this remote: sign in once with Git Credential Manager (git push in a terminal)".into()
        } else {
            "Git needs your credentials for this remote: sign in once (git push in a terminal) with a credential helper or an SSH key".into()
        };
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
/// When the push is refused because this branch rewrote commits the upstream has (a rebase,
/// an amend), the error is a [`RewrittenHistory`]: [`force_push`] is what's wanted then.
pub fn push(root: &Path, upstream: bool, remote: &str) -> Result<String> {
    if upstream {
        if let Err(e) = run(root, &["push"], None) {
            if is_rejected_push(&e)
                && let Some(upstream) = rewritten_upstream(root)
            {
                return Err(RewrittenHistory { upstream }.into());
            }
            return Err(e);
        }
    } else {
        run(root, &["push", "--set-upstream", remote, "HEAD"], None)?;
    }
    Ok("Pushed".into())
}

/// A push refused because the remote branch has commits this one doesn't.
pub fn is_rejected_push(e: &anyhow::Error) -> bool {
    e.to_string().starts_with("Push rejected")
}

/// The push was refused because this branch rewrote commits that its upstream has.
#[derive(Debug, Clone, PartialEq)]
pub struct RewrittenHistory {
    /// "origin/main".
    pub upstream: String,
}

impl std::fmt::Display for RewrittenHistory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Push rejected: you rewrote commits that are on {} (rebase or amend). Force Push replaces them there", self.upstream)
    }
}

impl std::error::Error for RewrittenHistory {}

/// The upstream ("origin/main") when it has commits this branch doesn't, and those are commits
/// the branch had itself before it rewrote them: the upstream's tip is in an earlier state of
/// the branch (its reflog). Commits someone else pushed aren't: those want a pull instead.
pub fn rewritten_upstream(root: &Path) -> Option<String> {
    let name = run(root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], None).ok()?.trim().to_string();
    let tip = run(root, &["rev-parse", "--verify", "--quiet", "@{upstream}"], None).ok()?.trim().to_string();
    if run(root, &["merge-base", "--is-ancestor", &tip, "HEAD"], None).is_ok() {
        // The branch has all of it: a plain push works.
        return None;
    }
    let branch = run(root, &["symbolic-ref", "--short", "-q", "HEAD"], None).ok()?.trim().to_string();
    had_commit(root, &branch, &tip).then_some(name)
}

/// Whether `id` was in the history of `branch` at some point (its reflog).
fn had_commit(root: &Path, branch: &str, id: &str) -> bool {
    let Ok(states) = run(root, &["log", "--walk-reflogs", "--format=%H", "-n", "300", &format!("refs/heads/{branch}")], None) else { return false };
    let mut seen = std::collections::HashSet::new();
    states.lines().map(str::trim).filter(|s| !s.is_empty() && seen.insert(s.to_string())).any(|s| run(root, &["merge-base", "--is-ancestor", id, s], None).is_ok())
}

/// Put this branch over its upstream after its commits were rewritten. Only over commits the
/// branch had itself (its reflog says so), and with a lease on exactly that commit
/// (`--force-with-lease=<branch>:<id>`): when someone pushed after the last fetch, or the
/// remote has commits this copy never took in, it's refused and nothing of theirs is lost.
/// (Not `--force-if-includes`: that needs the remote-tracking branch's reflog, which `git gc`
/// may have emptied, and then refuses every time.)
pub fn force_push(root: &Path) -> Result<String> {
    let branch = run(root, &["symbolic-ref", "--short", "-q", "HEAD"], None)
        .map(|b| b.trim().to_string())
        .ok()
        .filter(|b| !b.is_empty())
        .ok_or_else(|| anyhow!("HEAD is detached: switch to a branch to push it"))?;
    let target = run(root, &["for-each-ref", "--format=%(upstream:remotename) %(upstream:remoteref) %(upstream:short)", &format!("refs/heads/{branch}")], None)?;
    let mut parts = target.split_whitespace();
    let (Some(remote), Some(remote_ref), Some(upstream)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(anyhow!("{branch} has no upstream yet: push it first"));
    };
    let tip = run(root, &["rev-parse", "--verify", "--quiet", "@{upstream}"], None)?.trim().to_string();
    let ours = run(root, &["merge-base", "--is-ancestor", &tip, "HEAD"], None).is_ok() || had_commit(root, &branch, &tip);
    if !ours {
        return Err(anyhow!("Force push refused: {upstream} has commits this branch never had (someone else pushed them). Pull them first"));
    }
    match run(root, &["push", &format!("--force-with-lease={remote_ref}:{tip}"), remote, &format!("HEAD:{remote_ref}")], None) {
        Ok(_) => Ok(format!("Force-pushed to {upstream}")),
        Err(e) if is_rejected_push(&e) || e.to_string().contains("stale info") => {
            Err(anyhow!("Force push refused: someone pushed to {upstream} after your last fetch. Fetch and look at their commits first"))
        }
        Err(e) => Err(e),
    }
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
            Ok(_) => {
                forget_rebase_files(root);
                Ok("Rebase continued".into())
            }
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
    if kind == MergeKind::Rebase {
        forget_rebase_files(root);
    }
    Ok(format!("{} aborted", kind.noun()))
}

/// The to-do list and messages [`interactive_rebase`] left for a rebase that stopped half way,
/// once that rebase is over.
fn forget_rebase_files(root: &Path) {
    if crate::merge::merge_info(root).is_none()
        && let Ok(dir) = run(root, &["rev-parse", "--absolute-git-dir"], None)
    {
        let _ = std::fs::remove_dir_all(Path::new(dir.trim()).join("graphyne-rebase"));
    }
}

/// Copy a commit onto the current branch (`git cherry-pick`). Conflicts stop it like a merge
/// does (the Git tab's banner); a commit whose changes the branch has already is skipped.
pub fn cherry_pick(root: &Path, id: &str) -> Result<String> {
    let short = &id[..7.min(id.len())];
    match run(root, &["cherry-pick", id], None) {
        Ok(_) => Ok(format!("Cherry-picked {short}")),
        Err(e) if e.to_string().contains("is a merge") => Err(anyhow!("{short} is a merge commit: Graphyne cherry-picks ordinary commits only")),
        Err(e) if e.to_string().contains("now empty") || e.to_string().contains("nothing to commit") => {
            let _ = run(root, &["cherry-pick", "--skip"], None);
            Err(anyhow!("Nothing to cherry-pick: this branch already has the changes of {short}"))
        }
        Err(e) => Err(e),
    }
}

/// A stash: `stash@{index}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Stash {
    pub index: usize,
    /// Its message, or "WIP: <the commit it was made on>".
    pub message: String,
    /// The branch it was made on.
    pub branch: String,
    /// Unix seconds.
    pub time: i64,
}

impl Stash {
    pub fn name(&self) -> String {
        format!("stash@{{{}}}", self.index)
    }
}

/// The stashes, newest first.
pub fn stash_list(root: &Path) -> Result<Vec<Stash>> {
    Ok(parse_stash_list(&run(root, &["stash", "list", "--format=%gd%x1f%gs%x1f%ct"], None)?))
}

fn parse_stash_list(out: &str) -> Vec<Stash> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split('\u{1f}');
            let (name, subject, time) = (parts.next()?, parts.next()?, parts.next()?);
            let index = name.strip_prefix("stash@{")?.strip_suffix('}')?.parse().ok()?;
            // "On main: message" or "WIP on main: 1a2b3c4 the commit's summary".
            let (head, rest) = subject.split_once(": ").unwrap_or(("", subject));
            let (wip, branch) = match head.strip_prefix("WIP on ") {
                Some(b) => (true, b),
                None => (false, head.strip_prefix("On ").unwrap_or(head)),
            };
            let message = if wip { format!("WIP: {}", rest.split_once(' ').map(|(_, s)| s).unwrap_or(rest)) } else { rest.to_string() };
            Some(Stash { index, message, branch: branch.to_string(), time: time.trim().parse().unwrap_or(0) })
        })
        .collect()
}

/// Put every local change (new files too) away in a stash: the working tree is clean after.
pub fn stash_push(root: &Path, message: &str) -> Result<String> {
    let mut args = vec!["stash", "push", "--include-untracked"];
    let message = message.trim();
    if !message.is_empty() {
        args.extend(["-m", message]);
    }
    let out = run(root, &args, None)?;
    if out.contains("No local changes to save") {
        return Err(anyhow!("No local changes to stash"));
    }
    Ok("Stashed the changes".into())
}

/// Bring a stash's changes back (`pop`: and drop it). With conflicts the files are marked C
/// and the stash is kept.
pub fn stash_apply(root: &Path, index: usize, pop: bool) -> Result<String> {
    let name = format!("stash@{{{index}}}");
    match run(root, &["stash", if pop { "pop" } else { "apply" }, &name], None) {
        Ok(_) => Ok(if pop { "Applied the stash and dropped it".into() } else { "Applied the stash".into() }),
        Err(e) => {
            let conflicts = crate::status(root).map(|s| s.iter().any(|c| c.kind == ChangeKind::Conflicted)).unwrap_or(false);
            if conflicts {
                Err(anyhow!("The stash applied with conflicts: resolve the files marked C{}", if pop { " (the stash is kept)" } else { "" }))
            } else {
                Err(e)
            }
        }
    }
}

/// Delete a stash.
pub fn stash_drop(root: &Path, index: usize) -> Result<String> {
    run(root, &["stash", "drop", &format!("stash@{{{index}}}")], None)?;
    Ok("Dropped the stash".into())
}

/// The files a stash changes (new files it keeps too).
pub fn stash_files(root: &Path, index: usize) -> Result<Vec<(String, ChangeKind)>> {
    let out = run(root, &["stash", "show", "--name-status", "--include-untracked", &format!("stash@{{{index}}}")], None)?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let (status, path) = l.split_once('\t')?;
            let kind = match status.chars().next()? {
                'A' => ChangeKind::Added,
                'D' => ChangeKind::Deleted,
                'R' => ChangeKind::Renamed,
                _ => ChangeKind::Modified,
            };
            // A rename lists "old\tnew".
            Some((path.rsplit('\t').next().unwrap_or(path).to_string(), kind))
        })
        .collect())
}

/// A stashed file before and after the stash: (the commit it was made on, the stash).
pub fn stash_file_texts(root: &Path, index: usize, rel: &str) -> (String, String) {
    let show = |rev: String| run(root, &["show", &format!("{rev}:{rel}")], None).ok();
    let before = show(format!("stash@{{{index}}}^1")).unwrap_or_default();
    // New files a stash keeps are in its third parent.
    let after = show(format!("stash@{{{index}}}")).or_else(|| show(format!("stash@{{{index}}}^3"))).unwrap_or_default();
    (before, after)
}

/// A commit in a branch comparison.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub id: String,
    pub short_id: String,
    pub summary: String,
    pub author: String,
    /// Unix seconds.
    pub time: i64,
}

/// What differs between the current branch and another one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    /// Commits the other branch has and the current one doesn't (newest first).
    pub only_other: Vec<LogEntry>,
    /// Commits the current branch has and the other one doesn't.
    pub only_current: Vec<LogEntry>,
    /// Files whose content differs between the two (as the other branch has them: `Added`
    /// there, `Deleted` there…).
    pub files: Vec<(String, ChangeKind)>,
}

/// Compare the current branch (HEAD) with `other` ("feature", "origin/main").
pub fn compare_with(root: &Path, other: &str) -> Result<Comparison> {
    let log = |range: String| -> Result<Vec<LogEntry>> {
        let out = run(root, &["log", "--max-count=1000", "--format=%H%x1f%h%x1f%s%x1f%an%x1f%ct", &range, "--"], None)?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let mut p = l.split('\u{1f}');
                Some(LogEntry {
                    id: p.next()?.to_string(),
                    short_id: p.next()?.to_string(),
                    summary: p.next()?.to_string(),
                    author: p.next()?.to_string(),
                    time: p.next()?.trim().parse().unwrap_or(0),
                })
            })
            .collect())
    };
    let only_other = log(format!("HEAD..{other}"))?;
    let only_current = log(format!("{other}..HEAD"))?;
    let out = run(root, &["diff", "--name-status", "--no-renames", "HEAD", other, "--"], None)?;
    let files = out
        .lines()
        .filter_map(|l| {
            let (status, path) = l.split_once('\t')?;
            let kind = match status.chars().next()? {
                'A' => ChangeKind::Added,
                'D' => ChangeKind::Deleted,
                _ => ChangeKind::Modified,
            };
            Some((path.to_string(), kind))
        })
        .collect();
    Ok(Comparison { only_other, only_current, files })
}

/// A file as a revision has it ("HEAD", "feature"); `None` when it isn't there.
pub fn file_at(root: &Path, rev: &str, rel: &str) -> Option<String> {
    run(root, &["show", &format!("{rev}:{rel}")], None).ok()
}

/// `git tag`: a lightweight tag on commit `id`, or an annotated one when `message` isn't
/// empty.
pub fn create_tag(root: &Path, name: &str, id: &str, message: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') {
        return Err(anyhow!("Type a tag name (v1.0, release-2)"));
    }
    if message.trim().is_empty() {
        run(root, &["tag", name, id], None)?;
    } else {
        run(root, &["tag", "-a", name, "-m", message.trim(), id], None)?;
    }
    Ok(format!("Created tag {name}"))
}

pub fn delete_tag(root: &Path, name: &str) -> Result<String> {
    run(root, &["tag", "-d", name], None)?;
    Ok(format!("Deleted tag {name}"))
}

/// Send one tag to `remote`.
pub fn push_tag(root: &Path, remote: &str, name: &str) -> Result<String> {
    run(root, &["push", remote, &format!("refs/tags/{name}")], None)?;
    Ok(format!("Pushed tag {name} to {remote}"))
}

/// What happens to a commit when history is rewritten (`git rebase -i`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebaseAction {
    /// Keep it as it is.
    Pick,
    /// Keep it with a new message.
    Reword,
    /// Join it into the commit before it, keeping both messages.
    Squash,
    /// Join it into the commit before it, keeping only that one's message.
    Fixup,
    /// Leave it out.
    Drop,
}

impl RebaseAction {
    pub const ALL: [RebaseAction; 5] = [RebaseAction::Pick, RebaseAction::Reword, RebaseAction::Squash, RebaseAction::Fixup, RebaseAction::Drop];

    pub fn label(self) -> &'static str {
        match self {
            RebaseAction::Pick => "Pick",
            RebaseAction::Reword => "Reword",
            RebaseAction::Squash => "Squash",
            RebaseAction::Fixup => "Fixup",
            RebaseAction::Drop => "Drop",
        }
    }
}

/// A commit that can be rewritten, with its whole message.
#[derive(Clone, Debug, PartialEq)]
pub struct RebaseCommit {
    pub entry: LogEntry,
    pub message: String,
}

/// The commits from one up to HEAD, as [`interactive_rebase`] takes them.
#[derive(Clone, Debug, PartialEq)]
pub struct RebaseRange {
    /// The commit they go back onto (the oldest one's parent); `None` when the oldest is the
    /// repository's first commit.
    pub base: Option<String>,
    /// Oldest first.
    pub commits: Vec<RebaseCommit>,
    /// The branch being rewritten.
    pub branch: String,
    /// Remote branches that have some of these commits already ("origin/main").
    pub pushed_to: Vec<String>,
}

/// More than this is a job for the terminal.
const MAX_REBASE: usize = 300;

/// The commits from `from` up to HEAD (oldest first), if they can be rewritten: HEAD is on a
/// branch, `from` is in its history, nothing between them is a merge, and no merge or rebase
/// is stopped half way.
pub fn rebase_range(root: &Path, from: &str) -> Result<RebaseRange> {
    if let Some(info) = crate::merge::merge_info(root) {
        return Err(anyhow!("Finish or abort the {} in progress first", info.kind.noun().to_lowercase()));
    }
    let branch = run(root, &["symbolic-ref", "--short", "-q", "HEAD"], None)
        .map(|b| b.trim().to_string())
        .ok()
        .filter(|b| !b.is_empty())
        .ok_or_else(|| anyhow!("HEAD is detached: switch to a branch to rewrite its history"))?;
    let from = run(root, &["rev-parse", "--verify", "--quiet", &format!("{from}^{{commit}}")], None).map_err(|_| anyhow!("No commit {from}"))?.trim().to_string();
    let short = &from[..7.min(from.len())];
    if run(root, &["merge-base", "--is-ancestor", &from, "HEAD"], None).is_err() {
        return Err(anyhow!("{short} isn't in the history of {branch}: switch to its branch to rewrite it"));
    }
    let base = run(root, &["rev-parse", "--verify", "--quiet", &format!("{from}^")], None).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let range = match &base {
        Some(b) => format!("{b}..HEAD"),
        None => "HEAD".into(),
    };
    if run(root, &["rev-list", "--count", "--merges", &range], None)?.trim() != "0" {
        return Err(anyhow!("There are merge commits after {short}: Graphyne rewrites straight histories only"));
    }
    let out = run(root, &["log", "--reverse", "--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%ct%x1f%B", &range, "--"], None)?;
    let commits: Vec<RebaseCommit> = out
        .split('\u{1e}')
        .filter_map(|record| {
            let mut p = record.splitn(6, '\u{1f}');
            let id = p.next()?.trim().to_string();
            let entry = LogEntry { id, short_id: p.next()?.to_string(), summary: p.next()?.to_string(), author: p.next()?.to_string(), time: p.next()?.trim().parse().unwrap_or(0) };
            Some(RebaseCommit { entry, message: p.next().unwrap_or_default().trim_end().to_string() })
        })
        .collect();
    if commits.len() > MAX_REBASE {
        return Err(anyhow!("{} commits from {short} to HEAD: rewrite fewer at a time (at most {MAX_REBASE})", commits.len()));
    }
    // A remote branch with the oldest one has the ones before it too: that's enough to know.
    let pushed_to = run(root, &["for-each-ref", "--contains", &from, "--format=%(refname)", "refs/remotes"], None)
        .map(|o| o.lines().filter_map(|l| l.trim().strip_prefix("refs/remotes/")).filter(|r| !r.ends_with("/HEAD")).map(str::to_string).collect())
        .unwrap_or_default();
    Ok(RebaseRange { base, commits, branch, pushed_to })
}

/// One line of the new history.
#[derive(Clone, Debug, PartialEq)]
pub struct RebaseStep {
    pub id: String,
    pub action: RebaseAction,
    /// The new whole message of a Reword.
    pub message: String,
}

/// Rewrite the commits after `base` (`None`: from the first one) as `steps` say, in their
/// order (oldest first): `git rebase -i` with this to-do list instead of an editor. Local
/// changes are put away and back (`--autostash`). Conflicts stop it like a rebase does (the
/// Git tab's banner: resolve, then Continue or Abort).
pub fn interactive_rebase(root: &Path, base: Option<&str>, steps: &[RebaseStep]) -> Result<String> {
    use RebaseAction::*;
    let short = |id: &str| id.chars().take(7).collect::<String>();
    match steps.iter().find(|s| s.action != Drop) {
        None => return Err(anyhow!("Every commit would be dropped: keep at least one")),
        Some(s) if matches!(s.action, Squash | Fixup) => return Err(anyhow!("{} can't be squashed: no kept commit comes before it", short(&s.id))),
        _ => {}
    }
    if let Some(s) = steps.iter().find(|s| s.action == Reword && s.message.trim().is_empty()) {
        return Err(anyhow!("The new message of {} is empty", short(&s.id)));
    }
    let git_dir = PathBuf::from(run(root, &["rev-parse", "--absolute-git-dir"], None)?.trim());
    // The messages stay until the rebase is over: one stopped on conflicts still needs them.
    let work = git_dir.join("graphyne-rebase");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| anyhow!("Couldn't write {}: {e}", work.display()))?;
    // For git's sh: forward slashes, single quotes.
    let quoted = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\\', "/").replace('\'', r"'\''"));
    let mut todo = String::new();
    for (i, s) in steps.iter().enumerate() {
        let command = match s.action {
            Pick | Reword => "pick",
            Squash => "squash",
            Fixup => "fixup",
            Drop => "drop",
        };
        todo.push_str(&format!("{command} {}\n", s.id));
        if s.action == Reword {
            let file = work.join(format!("message-{i}.txt"));
            std::fs::write(&file, format!("{}\n", s.message.trim())).map_err(|e| anyhow!("Couldn't write {}: {e}", file.display()))?;
            todo.push_str(&format!("exec git commit --amend --allow-empty --no-verify --quiet -F {}\n", quoted(&file)));
        }
    }
    let todo_file = work.join("todo");
    std::fs::write(&todo_file, &todo).map_err(|e| anyhow!("Couldn't write {}: {e}", todo_file.display()))?;
    let editor = format!("cp {}", quoted(&todo_file));
    let mut args = vec!["rebase", "--interactive", "--autostash"];
    args.push(base.unwrap_or("--root"));
    match run_with(root, &args, None, &[("GIT_SEQUENCE_EDITOR", &editor)]) {
        Ok(_) => {
            let _ = std::fs::remove_dir_all(&work);
            let count = |a: &[RebaseAction]| steps.iter().filter(|s| a.contains(&s.action)).count();
            let done: Vec<String> = [(count(&[Squash, Fixup]), "squashed"), (count(&[Reword]), "reworded"), (count(&[Drop]), "dropped")]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, what)| format!("{n} {what}"))
                .collect();
            Ok(if done.is_empty() { "History rewritten".into() } else { format!("History rewritten: {}", done.join(", ")) })
        }
        Err(e) if crate::merge::merge_info(root).is_some() => {
            let conflicts = crate::status(root).map(|s| s.iter().any(|c| c.kind == ChangeKind::Conflicted)).unwrap_or(false);
            if conflicts {
                Err(anyhow!("The rebase stopped on conflicts: resolve the files marked C in the Git tab, then Continue (or Abort to go back)"))
            } else {
                Err(anyhow!("The rebase stopped: {e}. Continue or Abort it in the Git tab"))
            }
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&work);
            Err(e)
        }
    }
}

/// A file a commit changed.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangedFile {
    /// Its path after the commit.
    pub path: String,
    /// Its path before (a rename), else the same as `path`.
    pub old_path: String,
    pub kind: ChangeKind,
}

impl ChangedFile {
    /// The file before the commit (empty when the commit added it) and after (empty when it
    /// deleted it).
    pub fn texts(&self, root: &Path, id: &str) -> (String, String) {
        let before = if self.kind == ChangeKind::Added { None } else { file_at(root, &format!("{id}^"), &self.old_path) };
        let after = if self.kind == ChangeKind::Deleted { None } else { file_at(root, id, &self.path) };
        (before.unwrap_or_default(), after.unwrap_or_default())
    }
}

/// `--name-status` lines ("M\tpath", "R087\told\tnew") as files.
fn parse_name_status(text: &str) -> Vec<ChangedFile> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let status = parts.next()?;
            let first = parts.next()?.to_string();
            let second = parts.next().map(str::to_string);
            let kind = match status.chars().next()? {
                'A' => ChangeKind::Added,
                'D' => ChangeKind::Deleted,
                'R' => ChangeKind::Renamed,
                _ => ChangeKind::Modified,
            };
            // A copy ("C…\tsource\tcopy") is a new file made from another one.
            let kind = if status.starts_with('C') { ChangeKind::Added } else { kind };
            Some(match second {
                Some(new) if kind == ChangeKind::Renamed => ChangedFile { path: new, old_path: first, kind },
                Some(new) => ChangedFile { path: new.clone(), old_path: new, kind },
                None => ChangedFile { path: first.clone(), old_path: first, kind },
            })
        })
        .collect()
}

const ENTRY_FORMAT: &str = "--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%ct";

/// "%H\x1f%h\x1f%s\x1f%an\x1f%ct" as an entry.
fn parse_entry(line: &str) -> Option<LogEntry> {
    let mut p = line.split('\u{1f}');
    Some(LogEntry {
        id: p.next()?.trim().to_string(),
        short_id: p.next()?.to_string(),
        summary: p.next()?.to_string(),
        author: p.next()?.to_string(),
        time: p.next()?.trim().parse().unwrap_or(0),
    })
}

/// A commit in a file's history, with what it did to the file.
#[derive(Clone, Debug, PartialEq)]
pub struct FileCommit {
    pub entry: LogEntry,
    pub file: ChangedFile,
}

/// The commits that changed `rel`, newest first, following it through renames.
pub fn file_history(root: &Path, rel: &str) -> Result<Vec<FileCommit>> {
    let out = run(root, &["log", "--follow", "-M", "--max-count=2000", ENTRY_FORMAT, "--name-status", "--", rel], None)?;
    Ok(out
        .split('\u{1e}')
        .filter_map(|record| {
            let (head, rest) = record.split_once('\n').unwrap_or((record, ""));
            let entry = parse_entry(head)?;
            // A merge lists no change of its own here: the commits it brought in do.
            let file = parse_name_status(rest).into_iter().next()?;
            Some(FileCommit { entry, file })
        })
        .collect())
}

/// The commits that changed lines `first..=last` (1-based, as HEAD has the file) of `rel`,
/// newest first.
pub fn lines_history(root: &Path, rel: &str, first: usize, last: usize) -> Result<Vec<FileCommit>> {
    let range = format!("-L{},{}:{rel}", first.max(1), last.max(first).max(1));
    let out = run(root, &["log", "-s", "--format=%H", &range], None)?;
    let ids: Vec<&str> = out.lines().map(str::trim).filter(|l| l.len() >= 7).collect();
    let all = file_history(root, rel)?;
    Ok(ids
        .iter()
        .map(|id| {
            all.iter().find(|c| c.entry.id == *id).cloned().unwrap_or_else(|| {
                // Not in the --follow walk (a merge's own change): what the commit did to the
                // file as it is named now.
                let entry = run(root, &["show", "-s", "--format=%H%x1f%h%x1f%s%x1f%an%x1f%ct", id], None)
                    .ok()
                    .and_then(|o| parse_entry(o.trim()))
                    .unwrap_or_else(|| LogEntry { id: id.to_string(), short_id: id.chars().take(7).collect(), summary: String::new(), author: String::new(), time: 0 });
                FileCommit { entry, file: ChangedFile { path: rel.to_string(), old_path: rel.to_string(), kind: ChangeKind::Modified } }
            })
        })
        .collect())
}

/// One commit with its message and changed files.
#[derive(Clone, Debug, PartialEq)]
pub struct CommitDetails {
    pub entry: LogEntry,
    /// The whole message (summary and body).
    pub message: String,
    /// The files it changed (against its first parent, for a merge).
    pub files: Vec<ChangedFile>,
}

pub fn commit_details(root: &Path, id: &str) -> Result<CommitDetails> {
    let out = run(root, &["show", "--diff-merges=first-parent", "-M", "--format=%H%x1f%h%x1f%s%x1f%an%x1f%ct%x1f%B%x1e", "--name-status", id, "--"], None)?;
    let (head, files) = out.split_once('\u{1e}').ok_or_else(|| anyhow!("git show: unexpected output"))?;
    let mut parts = head.splitn(6, '\u{1f}');
    let mut next = || parts.next().unwrap_or_default().to_string();
    let entry = LogEntry { id: next(), short_id: next(), summary: next(), author: next(), time: next().trim().parse().unwrap_or(0) };
    let message = next().trim_end().to_string();
    Ok(CommitDetails { entry, message, files: parse_name_status(files) })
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

    /// Comparing two branches with the real `git`.
    #[test]
    fn compare_two_branches() {
        if git_exe().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphyne-git-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| run(&dir, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("old.txt"), "old\n").unwrap();
        crate::commit_paths(&dir, &["a.txt".into(), "old.txt".into()], "Base").unwrap();
        git(&["switch", "-q", "-c", "feature"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        std::fs::remove_file(dir.join("old.txt")).unwrap();
        crate::commit_paths(&dir, &["a.txt".into(), "new.txt".into(), "old.txt".into()], "Feature work").unwrap();
        git(&["switch", "-q", "main"]);
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        crate::commit_paths(&dir, &["b.txt".into()], "Main work").unwrap();

        let c = compare_with(&dir, "feature").unwrap();
        assert_eq!(c.only_other.iter().map(|e| e.summary.as_str()).collect::<Vec<_>>(), ["Feature work"]);
        assert_eq!(c.only_current.iter().map(|e| e.summary.as_str()).collect::<Vec<_>>(), ["Main work"]);
        assert_eq!(c.only_other[0].author, "Test");
        let mut files = c.files.clone();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            files,
            [
                ("a.txt".to_string(), ChangeKind::Modified),
                ("b.txt".to_string(), ChangeKind::Deleted),
                ("new.txt".to_string(), ChangeKind::Added),
                ("old.txt".to_string(), ChangeKind::Deleted),
            ]
        );
        assert_eq!(file_at(&dir, "feature", "a.txt").as_deref(), Some("one\ntwo\n"));
        assert_eq!(file_at(&dir, "HEAD", "new.txt"), None);
        assert!(compare_with(&dir, "no-such-branch").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file's history (through a rename), a line range's history and one commit's files,
    /// with the real `git`.
    #[test]
    fn file_line_and_commit_history() {
        if git_exe().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphyne-git-filelog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| run(&dir, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        let body = "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\nfn e() {}\nfn f() {}\n";
        std::fs::write(dir.join("old.rs"), body).unwrap();
        std::fs::write(dir.join("other.txt"), "x\n").unwrap();
        crate::commit_paths(&dir, &["old.rs".into(), "other.txt".into()], "Start").unwrap();
        std::fs::write(dir.join("old.rs"), body.replace("fn b() {}", "fn b() { 1 }")).unwrap();
        crate::commit_paths(&dir, &["old.rs".into()], "Change b").unwrap();
        git(&["mv", "old.rs", "new.rs"]);
        git(&["commit", "-q", "-m", "Rename\n\nold.rs is new.rs now"]);
        std::fs::write(dir.join("new.rs"), body.replace("fn b() {}", "fn b() { 1 }").replace("fn e() {}", "fn e() { 2 }")).unwrap();
        crate::commit_paths(&dir, &["new.rs".into()], "Change e").unwrap();

        let h = file_history(&dir, "new.rs").unwrap();
        assert_eq!(h.iter().map(|c| c.entry.summary.as_str()).collect::<Vec<_>>(), ["Change e", "Rename", "Change b", "Start"]);
        assert_eq!(h[1].file, ChangedFile { path: "new.rs".into(), old_path: "old.rs".into(), kind: ChangeKind::Renamed });
        assert_eq!(h[2].file.path, "old.rs");
        assert_eq!(h[3].file.kind, ChangeKind::Added);
        assert_eq!(h[0].entry.author, "Test");
        // What "Change b" did, as the file was called then.
        let (before, after) = h[2].file.texts(&dir, &h[2].entry.id);
        assert_eq!((before.as_str(), after.contains("fn b() { 1 }")), (body, true));
        assert_eq!(h[3].file.texts(&dir, &h[3].entry.id).0, "");

        // Line 2 (fn b) changed in "Change b" and was added in "Start"; line 5 (fn e) in
        // "Change e" and "Start".
        let names = |v: Vec<FileCommit>| v.into_iter().map(|c| c.entry.summary).collect::<Vec<_>>();
        assert_eq!(names(lines_history(&dir, "new.rs", 2, 2).unwrap()), ["Change b", "Start"]);
        assert_eq!(names(lines_history(&dir, "new.rs", 5, 5).unwrap()), ["Change e", "Start"]);

        let d = commit_details(&dir, &h[1].entry.id).unwrap();
        assert_eq!(d.entry.summary, "Rename");
        assert_eq!(d.message, "Rename\n\nold.rs is new.rs now");
        assert_eq!(d.files, [ChangedFile { path: "new.rs".into(), old_path: "old.rs".into(), kind: ChangeKind::Renamed }]);
        let first = commit_details(&dir, &h[3].entry.id).unwrap();
        assert_eq!(first.files.iter().map(|f| (f.path.as_str(), f.kind)).collect::<Vec<_>>(), [("old.rs", ChangeKind::Added), ("other.txt", ChangeKind::Added)]);
        assert!(commit_details(&dir, "no-such-commit").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tags: lightweight and annotated ones in the history, pushed to a remote, deleted.
    #[test]
    fn tags() {
        if git_exe().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphyne-git-tags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (work, remote) = (dir.join("work"), dir.join("remote.git"));
        std::fs::create_dir_all(&work).unwrap();
        let git = |at: &Path, args: &[&str]| run(at, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        git(&dir, &["init", "-q", "--bare", "remote.git"]);
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["config", "user.name", "Test"]);
        git(&work, &["config", "user.email", "test@example.com"]);
        git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
        std::fs::write(work.join("a.txt"), "one\n").unwrap();
        crate::commit_paths(&work, &["a.txt".into()], "First").unwrap();
        let first = git(&work, &["rev-parse", "HEAD"]).trim().to_string();
        std::fs::write(work.join("a.txt"), "two\n").unwrap();
        crate::commit_paths(&work, &["a.txt".into()], "Second").unwrap();

        assert_eq!(create_tag(&work, " v1.0 ", &first, "").unwrap(), "Created tag v1.0");
        create_tag(&work, "release-1", &first, "The first release\n\nNotes").unwrap();
        assert!(create_tag(&work, "v1.0", &first, "").is_err(), "the tag exists");
        assert!(create_tag(&work, "-x", &first, "").is_err());
        let log = crate::log(&work, 10).unwrap();
        let tagged = log.iter().find(|c| c.id == first).unwrap();
        let mut tags = tagged.tags.clone();
        tags.sort();
        assert_eq!(tags, ["release-1", "v1.0"]);
        assert!(!tagged.refs.iter().any(|r| r.contains("v1.0")), "tags aren't branches: {:?}", tagged.refs);
        assert_eq!(log[0].refs, ["main"]);

        assert_eq!(push_tag(&work, "origin", "release-1").unwrap(), "Pushed tag release-1 to origin");
        assert!(git(&remote, &["tag", "--list"]).lines().any(|l| l == "release-1"));
        assert_eq!(delete_tag(&work, "v1.0").unwrap(), "Deleted tag v1.0");
        assert!(delete_tag(&work, "v1.0").is_err());
        assert_eq!(crate::log(&work, 10).unwrap().iter().find(|c| c.id == first).unwrap().tags, ["release-1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Interactive rebase: squash, reword, reorder, fixup, drop, from the first commit, with
    /// local changes, and one that stops on a conflict.
    #[test]
    fn rewrite_history() {
        if git_exe().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphyne-git-rebase-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (work, remote) = (dir.join("work"), dir.join("remote.git"));
        std::fs::create_dir_all(&work).unwrap();
        let git = |at: &Path, args: &[&str]| run(at, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        git(&dir, &["init", "-q", "--bare", "remote.git"]);
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["config", "user.name", "Test"]);
        git(&work, &["config", "user.email", "test@example.com"]);
        git(&work, &["config", "core.autocrlf", "false"]);
        git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let mut ids = Vec::new();
        for (file, message) in [("a.txt", "First"), ("b.txt", "Second"), ("c.txt", "Third"), ("d.txt", "Fourth"), ("e.txt", "Fifth\n\nWith a body")] {
            std::fs::write(work.join(file), format!("{file}\n")).unwrap();
            crate::commit_paths(&work, &[file.into()], message).unwrap();
            ids.push(git(&work, &["rev-parse", "HEAD"]).trim().to_string());
            if file == "c.txt" {
                git(&work, &["push", "-q", "origin", "main"]);
            }
        }
        // The branch only: the History log has origin/main too.
        let summaries = || git(&work, &["log", "--format=%s", "HEAD"]).lines().map(str::to_string).collect::<Vec<_>>();
        let head_ids = || git(&work, &["log", "--format=%H", "HEAD"]).lines().map(str::to_string).collect::<Vec<_>>();
        let step = |id: &str, action: RebaseAction, message: &str| RebaseStep { id: id.to_string(), action, message: message.to_string() };

        // Second up to HEAD: four commits, the first two of them pushed.
        let range = rebase_range(&work, &ids[1]).unwrap();
        assert_eq!(range.base.as_deref(), Some(ids[0].as_str()));
        assert_eq!(range.branch, "main");
        assert_eq!(range.commits.iter().map(|c| c.entry.summary.as_str()).collect::<Vec<_>>(), ["Second", "Third", "Fourth", "Fifth"]);
        assert_eq!(range.commits[3].message, "Fifth\n\nWith a body");
        assert_eq!(range.pushed_to, ["origin/main"]);
        assert!(rebase_range(&work, &ids[3]).unwrap().pushed_to.is_empty());

        // Nothing that git would refuse half way gets to it.
        use RebaseAction::*;
        assert!(interactive_rebase(&work, Some(&ids[0]), &[step(&ids[1], Squash, ""), step(&ids[2], Pick, "")]).is_err());
        assert!(interactive_rebase(&work, Some(&ids[0]), &[step(&ids[1], Drop, ""), step(&ids[2], Fixup, "")]).is_err());
        assert!(interactive_rebase(&work, Some(&ids[0]), &[step(&ids[1], Drop, "")]).is_err());
        assert!(interactive_rebase(&work, Some(&ids[0]), &[step(&ids[1], Reword, "  ")]).is_err());
        assert_eq!(summaries().len(), 5, "nothing changed");

        // Local changes are put away and come back.
        std::fs::write(work.join("a.txt"), "a.txt\nlocal\n").unwrap();
        // Third joins Second; Fifth gets a new message and goes before Fourth.
        let done = interactive_rebase(
            &work,
            range.base.as_deref(),
            &[step(&ids[1], Pick, ""), step(&ids[2], Squash, ""), step(&ids[4], Reword, "Fifth, renamed\n\nA new body"), step(&ids[3], Pick, "")],
        )
        .unwrap();
        assert_eq!(done, "History rewritten: 1 squashed, 1 reworded");
        assert_eq!(summaries(), ["Fourth", "Fifth, renamed", "Second", "First"]);
        assert_eq!(crate::head_message(&work).unwrap(), "Fourth");
        let log = head_ids();
        assert_eq!(commit_details(&work, &log[1]).unwrap().message, "Fifth, renamed\n\nA new body");
        let squashed = commit_details(&work, &log[2]).unwrap();
        assert!(squashed.message.contains("Second") && squashed.message.contains("Third") && !squashed.message.contains('#'), "{}", squashed.message);
        assert_eq!(squashed.files.len(), 2);
        assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "a.txt\nlocal\n");
        let git_dir = work.join(".git");
        assert!(!git_dir.join("graphyne-rebase").exists());

        // Fourth folds into Fifth (its message goes), Second is dropped.
        let log = head_ids();
        let range = rebase_range(&work, &log[2]).unwrap();
        let done = interactive_rebase(&work, range.base.as_deref(), &[step(&log[2], Drop, ""), step(&log[1], Pick, ""), step(&log[0], Fixup, "")]).unwrap();
        assert_eq!(done, "History rewritten: 1 squashed, 1 dropped");
        assert_eq!(summaries(), ["Fifth, renamed", "First"]);
        assert!(!work.join("b.txt").exists() && work.join("d.txt").exists());

        // From the very first commit.
        let range = rebase_range(&work, &ids[0]).unwrap();
        assert_eq!((range.base.clone(), range.commits.len()), (None, 2));
        let first = range.commits[0].entry.id.clone();
        interactive_rebase(&work, None, &[step(&first, Reword, "Start"), step(&range.commits[1].entry.id, Pick, "")]).unwrap();
        assert_eq!(summaries(), ["Fifth, renamed", "Start"]);

        // Two commits that change the same line, swapped: it stops on the conflict.
        git(&work, &["checkout", "-q", "--", "a.txt"]);
        for text in ["one\n", "two\n"] {
            std::fs::write(work.join("a.txt"), text).unwrap();
            crate::commit_paths(&work, &["a.txt".into()], text.trim()).unwrap();
        }
        let log = head_ids();
        let err = interactive_rebase(&work, Some(&log[2]), &[step(&log[0], Pick, ""), step(&log[1], Pick, "")]).unwrap_err().to_string();
        assert!(err.contains("conflicts"), "{err}");
        assert!(rebase_range(&work, &log[1]).is_err(), "not while a rebase is stopped");
        assert!(git_dir.join("graphyne-rebase").exists(), "kept while the rebase is stopped");
        abort_merge(&work, MergeKind::Rebase).unwrap();
        assert!(!git_dir.join("graphyne-rebase").exists(), "gone with the rebase");
        assert_eq!(summaries(), ["two", "one", "Fifth, renamed", "Start"]);

        // Merges in between, a commit from another branch, a detached HEAD.
        git(&work, &["switch", "-q", "-c", "side", "HEAD~1"]);
        std::fs::write(work.join("side.txt"), "side\n").unwrap();
        crate::commit_paths(&work, &["side.txt".into()], "Side").unwrap();
        let side = git(&work, &["rev-parse", "HEAD"]).trim().to_string();
        git(&work, &["switch", "-q", "main"]);
        assert!(rebase_range(&work, &side).unwrap_err().to_string().contains("isn't in the history"));
        git(&work, &["merge", "-q", "--no-ff", "side"]);
        assert!(rebase_range(&work, &log[2]).unwrap_err().to_string().contains("merge commits"));
        git(&work, &["switch", "-q", "--detach", "HEAD"]);
        assert!(rebase_range(&work, &log[2]).unwrap_err().to_string().contains("detached"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A push after rewriting pushed commits asks for a force push, which goes through; it
    /// is refused over commits someone else pushed.
    #[test]
    fn force_push_after_rewriting() {
        if git_exe().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphyne-git-force-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |at: &Path, args: &[&str]| run(at, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        let (work, other, remote) = (dir.join("work"), dir.join("other"), dir.join("remote.git"));
        git(&dir, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        git(&dir, &["clone", "-q", remote.to_str().unwrap(), "work"]);
        for at in [&work] {
            git(at, &["config", "user.name", "Test"]);
            git(at, &["config", "user.email", "test@example.com"]);
        }
        git(&work, &["switch", "-q", "-c", "main"]);
        for (file, message) in [("a.txt", "First"), ("b.txt", "Second")] {
            std::fs::write(work.join(file), "x\n").unwrap();
            crate::commit_paths(&work, &[file.into()], message).unwrap();
        }
        push(&work, false, "origin").unwrap();
        assert_eq!(rewritten_upstream(&work), None, "nothing to force");

        // Second gets a new message: the push asks for a force push, which goes through.
        git(&work, &["commit", "-q", "--amend", "-m", "Second, reworded"]);
        let err = push(&work, true, "origin").unwrap_err();
        assert_eq!(err.downcast_ref::<RewrittenHistory>(), Some(&RewrittenHistory { upstream: "origin/main".into() }), "{err}");
        assert_eq!(force_push(&work).unwrap(), "Force-pushed to origin/main");
        let head = git(&work, &["rev-parse", "HEAD"]);
        assert_eq!(git(&remote, &["rev-parse", "main"]), head);

        // Without the remote-tracking branch's reflog (git gc may empty it) too.
        git(&work, &["commit", "-q", "--amend", "-m", "Second, once more"]);
        let _ = std::fs::remove_file(work.join(".git/logs/refs/remotes/origin/main"));
        assert!(push(&work, true, "origin").unwrap_err().downcast_ref::<RewrittenHistory>().is_some());
        force_push(&work).unwrap();
        assert_eq!(git(&remote, &["rev-parse", "main"]), git(&work, &["rev-parse", "HEAD"]));

        // Someone else pushes Third; this copy rewrites its last commit again without fetching.
        git(&dir, &["clone", "-q", remote.to_str().unwrap(), "other"]);
        git(&other, &["config", "user.name", "Other"]);
        git(&other, &["config", "user.email", "other@example.com"]);
        std::fs::write(other.join("c.txt"), "x\n").unwrap();
        crate::commit_paths(&other, &["c.txt".into()], "Third").unwrap();
        git(&other, &["push", "-q"]);
        let theirs = git(&other, &["rev-parse", "HEAD"]);
        git(&work, &["commit", "-q", "--amend", "-m", "Second, again"]);
        // As far as this copy knows it rewrote its own commits, but the lease protects Third.
        assert!(push(&work, true, "origin").unwrap_err().downcast_ref::<RewrittenHistory>().is_some());
        let err = force_push(&work).unwrap_err().to_string();
        assert!(err.starts_with("Force push refused"), "{err}");
        assert_eq!(git(&remote, &["rev-parse", "main"]), theirs);
        // Once fetched, Third is someone else's commit: pull, no force push.
        git(&work, &["fetch", "-q"]);
        let err = push(&work, true, "origin").unwrap_err();
        assert!(err.downcast_ref::<RewrittenHistory>().is_none() && err.to_string().contains("Pull first"), "{err}");
        assert_eq!(rewritten_upstream(&work), None);
        assert!(force_push(&work).unwrap_err().to_string().starts_with("Force push refused"));
        assert_eq!(git(&remote, &["rev-parse", "main"]), theirs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stash, amend and cherry-pick with the real `git` in a temporary repository.
    #[test]
    fn stash_amend_and_cherry_pick() {
        if git_exe().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graphyne-git-stash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| run(&dir, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        crate::commit_paths(&dir, &["a.txt".into()], "First").unwrap();

        // Stash a change and a new file; the tree is clean, the stash lists both.
        assert!(stash_push(&dir, "").is_err(), "nothing to stash yet");
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        stash_push(&dir, "half done").unwrap();
        assert!(crate::status(&dir).unwrap().is_empty());
        let list = stash_list(&dir).unwrap();
        assert_eq!((list.len(), list[0].message.as_str(), list[0].branch.as_str(), list[0].name()), (1, "half done", "main", "stash@{0}".to_string()));
        let mut files = stash_files(&dir, 0).unwrap();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(files, [("a.txt".to_string(), ChangeKind::Modified), ("new.txt".to_string(), ChangeKind::Added)]);
        assert_eq!(stash_file_texts(&dir, 0, "a.txt"), ("one\n".to_string(), "one\ntwo\n".to_string()));
        assert_eq!(stash_file_texts(&dir, 0, "new.txt"), (String::new(), "new\n".to_string()));
        // Apply keeps it, pop drops it.
        stash_apply(&dir, 0, false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "new\n");
        assert_eq!(stash_list(&dir).unwrap().len(), 1);
        git(&["checkout", "--", "a.txt"]);
        std::fs::remove_file(dir.join("new.txt")).unwrap();
        stash_apply(&dir, 0, true).unwrap();
        assert!(stash_list(&dir).unwrap().is_empty());

        // A stash that conflicts with a newer commit: files marked C, the stash kept.
        stash_push(&dir, "conflicting").unwrap();
        std::fs::write(dir.join("a.txt"), "one\nTWO\n").unwrap();
        crate::commit_paths(&dir, &["a.txt".into()], "Second").unwrap();
        let err = stash_apply(&dir, 0, true).unwrap_err().to_string();
        assert!(err.contains("conflicts") && err.contains("kept"), "{err}");
        assert!(crate::status(&dir).unwrap().iter().any(|c| c.kind == ChangeKind::Conflicted));
        assert_eq!(stash_list(&dir).unwrap().len(), 1);
        git(&["reset", "-q", "--hard"]);
        let _ = std::fs::remove_file(dir.join("new.txt"));
        stash_drop(&dir, 0).unwrap();
        assert!(stash_list(&dir).unwrap().is_empty());

        // Amend: the message only, then a forgotten file; still one commit after "First".
        assert_eq!(crate::head_message(&dir).as_deref(), Some("Second"));
        crate::commit_selection(&dir, &[], &[], "Second, better", true).unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        crate::commit_selection(&dir, &["b.txt".into()], &[], "", true).unwrap();
        let log = crate::log(&dir, 10).unwrap();
        assert_eq!(log.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>(), ["Second, better", "First"]);
        assert!(crate::status(&dir).unwrap().is_empty());
        assert!(!crate::head_pushed(&dir));

        // Cherry-pick a commit of another branch; again: nothing left to pick.
        git(&["switch", "-q", "-c", "feature"]);
        std::fs::write(dir.join("c.txt"), "c\n").unwrap();
        crate::commit_paths(&dir, &["c.txt".into()], "Feature work").unwrap();
        let id = git(&["rev-parse", "HEAD"]).trim().to_string();
        git(&["switch", "-q", "main"]);
        assert!(cherry_pick(&dir, &id).unwrap().starts_with("Cherry-picked"));
        assert_eq!(std::fs::read_to_string(dir.join("c.txt")).unwrap(), "c\n");
        let again = cherry_pick(&dir, &id).unwrap_err().to_string();
        assert!(again.starts_with("Nothing to cherry-pick"), "{again}");
        assert!(crate::merge::merge_info(&dir).is_none(), "no cherry-pick left in progress");
        let _ = std::fs::remove_dir_all(&dir);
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
