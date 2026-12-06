# xattr 0.2.3 — local change for Graphyne

This is xattr 0.2.3 from crates.io (MIT or Apache-2.0, see `LICENSE-MIT` / `LICENSE-APACHE`,
© Steven Allen), used through `[patch.crates-io]` in the workspace `Cargo.toml`. GPUI's HTTP
client needs it on Unix through `zed-async-tar`, which asks for xattr 0.2.

- `src/sys/mod.rs` — libc 0.2.191 no longer has `ENOATTR` on Linux, so the published crate
  does not build there. On Linux and Android it is now `ENODATA` (which glibc's `ENOATTR`
  stands for); other systems are unchanged.
- `Cargo.toml` — the dev-dependency on `tempfile` is dropped; the `tests/` folder is not vendored.
