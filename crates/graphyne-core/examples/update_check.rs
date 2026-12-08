//! An update the way the IDE does it, without the IDE: ask for the releases (`GRAPHYNE_UPDATE_URL`,
//! as the running version `GRAPHYNE_UPDATE_CURRENT`), download the package of this computer,
//! check its SHA-256, unpack it and put it in place of the copy in `<app-dir>` (the folder of
//! graphyne; on macOS a bundle's `Contents/MacOS`).
//!
//!     update_check <app-dir> <work-dir>

use graphyne_core::update;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(app_dir), Some(work)) = (args.next().map(PathBuf::from), args.next().map(PathBuf::from)) else {
        eprintln!("usage: update_check <app-dir> <work-dir>");
        std::process::exit(2);
    };
    let fail = |what: &str, e: String| -> ! {
        println!("FAIL {what}: {e}");
        std::process::exit(1);
    };
    let release = match update::check() {
        Ok(Some(r)) => r,
        Ok(None) => fail("check", "no newer release with a package for this computer".into()),
        Err(e) => fail("check", e),
    };
    println!("· found {} ({})", release.version, release.zip_name);
    let staged = update::download(&release, &work).unwrap_or_else(|e| fail("download", e));
    println!("· unpacked {}", staged.display());
    update::put_in_place(&staged, &app_dir).unwrap_or_else(|e| fail("install", e));
    println!("PASS updated to {}", release.version);
}
