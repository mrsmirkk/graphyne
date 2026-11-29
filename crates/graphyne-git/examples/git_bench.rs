//! Times the Git operations the UI runs on a repository: status (Git panel), the history
//! log with its graph (History panel) and a file diff against HEAD.
//!
//! `cargo run --release -p graphyne-git --example git_bench -- <repo> [file-in-repo]`

use std::path::PathBuf;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(args.get(1).expect("usage: git_bench <repo> [file]"));
    graphyne_git::init();
    let time = |label: &str, t: Instant| println!("{label:<28} {:>9.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let info = graphyne_git::discover(&root).expect("not a Git repository");
    time("discover", t);

    let t = Instant::now();
    let status = graphyne_git::status(&info.root)?;
    time(&format!("status ({} changes)", status.len()), t);

    for limit in [2000, 20_000] {
        let t = Instant::now();
        let commits = graphyne_git::log(&info.root, limit)?;
        time(&format!("log {limit} ({} commits)", commits.len()), t);
        let t = Instant::now();
        let rows = graphyne_git::graph(&commits);
        time(&format!("graph ({} rows)", rows.len()), t);
    }
    Ok(())
}
