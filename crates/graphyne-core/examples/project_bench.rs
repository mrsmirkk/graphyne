//! Times what a big project costs Graphyne: the file index behind Search Everywhere and
//! Find in Files.
//!
//! `cargo run --release -p graphyne-core --example project_bench -- <folder> [query]`

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(args.get(1).expect("usage: project_bench <folder> [query]"));
    let query = args.get(2).cloned().unwrap_or_else(|| "TODO".to_string());
    let time = |label: &str, t: Instant| println!("{label:<36} {:>9.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let files = graphyne_core::project::walk_project_files(&root, 200_000);
    time(&format!("index walk ({} files)", files.len()), t);

    for q in [query.as_str(), "zzqxjv_no_such_text"] {
        let t = Instant::now();
        let hits = graphyne_core::project::find_in_files(&root, q, 2000);
        time(&format!("find in files {q:?} ({} hits)", hits.len()), t);
    }
}
