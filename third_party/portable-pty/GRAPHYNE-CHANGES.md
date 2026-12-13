# portable-pty 0.9.0 — local change for Graphyne

This is portable-pty 0.9.0 from crates.io (MIT, see `LICENSE.md`, © Wez Furlong), used through
`[patch.crates-io]` in the workspace `Cargo.toml`. Graphyne's terminal runs on it.

- `src/win/psuedocon.rs` — ConPTY's functions (`CreatePseudoConsole`, `ResizePseudoConsole`,
  `ClosePseudoConsole`) were declared through the `shared_library!` macro, which makes them
  `extern "C"`. Windows exports them as `extern "system"` (stdcall), which on 32-bit Windows pops
  its own arguments: every call left the stack off, and Graphyne crashed when the terminal was
  first sized. They are now `extern "system"` function pointers from `LoadLibraryW` and
  `GetProcAddress`, in the same order as before (kernel32.dll, then a `conpty.dll` next to the
  program if there is one). On 64-bit Windows the two conventions are the same.
- `Cargo.toml` — `shared_library` is dropped, winapi gets `libloaderapi`; the examples are not
  vendored.
