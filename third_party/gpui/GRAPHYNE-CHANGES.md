# gpui 0.2.2 — local changes for Graphyne

This is gpui 0.2.2 from crates.io (Apache-2.0, see `LICENSE-APACHE`, © Zed Industries),
used through `[patch.crates-io]` in the workspace `Cargo.toml`. The `examples/` and `docs/`
folders of the published crate are not vendored; their `[[example]]` entries were removed
from `Cargo.toml`. Everything else is unchanged except:

- `src/platform/windows/directx_devices.rs` — the adapter search kept no device: it created
  a Direct3D 11 device per adapter only to test support, dropped it, then created the real
  device again. On hybrid-GPU laptops each creation costs a large part of startup. The probe
  device (with its context and feature level) is now the one that is used.
- `src/platform/windows/platform.rs`, `directx_devices.rs`, `directx_renderer.rs`, `window.rs` —
  optional timing of the platform start-up, renderer and window creation steps, printed to
  stderr when `GRAPHYNE_STARTUP_TRACE` is set.
- `src/platform/windows/directx_devices.rs` — which GPU renders: upstream takes the first
  adapter Windows lists, which on hybrid laptops can be the discrete NVIDIA GPU; creating a
  device there cost ~250 ms of start-up (waking its driver) against ~70–110 ms on the
  integrated GPU. The minimum-power adapter now goes first when a display is connected to it
  (a laptop's own screen); on desktops whose monitors hang on the discrete card the order is
  Windows' own. "High performance" for graphyne.exe in Windows Settings > Display > Graphics
  (`HKCU\Software\Microsoft\DirectX\UserGpuPreferences`) is respected, and `GRAPHYNE_GPU=high`
  / `low` / `default` overrides it. `get_adapter` no longer reaches `unreachable!()` when no
  adapter supports Direct3D 11: it returns an error.
- `src/platform/windows/events.rs`, `window.rs` — closing a window: upstream revoked its OLE
  drop target only when the platform window was dropped, after WM_DESTROY, when the HWND was
  gone; RevokeDragDrop failed ("Invalid window handle"), and OLE kept the drop target, and with
  it the window's state and GPU buffers, for good. WM_DESTROY now revokes it, and the drop
  only destroys a window that still exists.
- `src/window.rs` — the activation callback ignores a window that is already closed (Windows
  deactivates it afterwards), instead of logging "window not found".
- `src/platform/windows/keyboard.rs` — punctuation keys were named by the active layout, so
  on the Russian (or any non-Latin) layout Ctrl+/ arrived as `ctrl-.`, Ctrl+[ as `ctrl-х`,
  and those shortcuts and terminal control codes never matched (letter keys were fine:
  `MapVirtualKeyW` names them A–Z on every layout). When the layout's letter keys don't
  type Latin letters, `Keystroke.key` is now the US-layout character of the physical key
  (`us_layout_key`, `layout_is_non_latin`, cached per layout); `key_char` and typed text
  still follow the active layout.
- `src/platform/windows/window.rs`, `display.rs` — window placement on monitors with different
  scale factors: the requested bounds are in the target display's logical pixels, but were
  converted with the scale of the monitor the window is created on (the primary). A window
  restored on a 125 % monitor next to a 100 % one opened across both and moved on every
  restore. The position now uses the target display's scale (`WindowsDisplay::scale_factor`)
  and the size takes back the resize-border growth of WM_DPICHANGED. Nothing changes when all
  monitors share one scale.
- `src/platform.rs`, `src/platform/windows/platform.rs` — `PathPromptOptions::directory`: the
  folder an open dialog starts in (File > Open File… opens in the project, not wherever the last
  dialog of any app was). Used on Windows like the existing folder of the save dialog; other
  platforms ignore it.
- `src/window.rs`, `src/elements/div.rs`, `src/elements/text.rs` — a tooltip over something
  that gets covered: a click that opens a modal doesn't cancel a tooltip still waiting to show,
  and the visible tooltip was kept as long as the mouse stayed inside the element's bounds
  (upstream's own TODO in `handle_tooltip_mouse_move`), so a Git row's tooltip appeared on top
  of the merge window. The element now records its hitbox of the frame being drawn
  (`tooltip_hitbox`), and the tooltip's prepaint check hit-tests the finished frame
  (`Window::hitbox_hovered_in_next_frame`): a covered element's tooltip goes away.
- `src/platform/linux/wayland/client.rs` — `xdg_wm_base` was bound at versions 2–5 only, so
  on WSLg (whose compositor offers version 1) Graphyne panicked at start with
  `UnsupportedVersion`. Version 1 is accepted: versions 2–5 only add events (tiled states,
  configure bounds, window-manager capabilities) that gpui handles when they come.
- `src/platform/linux/wayland/window.rs` — a new window got no title on Wayland (X11 sets
  it from `TitlebarOptions`), so taskbars and window switchers showed the compositor's
  placeholder ("top-level window of graphyne") until something called `set_title`. The
  title is set when the toplevel is created.
- `src/platform/linux/wayland/client.rs` — the outputs were bound at start, but their geometry
  only arrived once the event loop ran, after the first window was opened: `displays()` was
  empty for it, and it couldn't be sized for the screen. One roundtrip at start reads them.
- `src/platform/linux/x11/display.rs`, `client.rs`, `window.rs` — a display was a whole X
  screen, which spans every monitor: with two monitors a new window was sized for their
  combined width and centred across the seam. Displays are now the screen's RandR 1.5
  monitors (ids above `0x1000` encode the screen and the monitor; the primary monitor is
  the primary display), and the whole screen only when RandR can't list them.
- `src/platform/linux/x11/window.rs` — the fallback to the window manager's frame was logged
  as "no compositor present" even with a compositor (WSLg's has one, but no
  `_GTK_FRAME_EXTENTS`); the message names both conditions.
- `src/platform/linux/wayland/window.rs` — a frame callback that arrived just after a window
  closed (its surface destroyed, the client not yet told) ran the app's frame code for a
  window it had removed: "window not found" was logged twice. Such a frame is skipped.
- `src/platform/windows/direct_write.rs` — start-up asked DirectWrite for the system font
  collection with `checkForUpdates` on, which compares its font cache with the fonts folder
  (about 70 ms, on the critical path). It is asked without the check; a font not found later
  still refreshes the collection with it (`update_system_font_collection`).
- `src/platform/windows/window.rs` — `RegisterDragDrop` (several ms the first time, while OLE
  loads) ran before the window was shown. It runs on the foreground executor once the
  window is open; a window closed before then isn't registered.
- `src/platform/linux/x11/client.rs` — closing a window (WM_DELETE_WINDOW: Alt+F4, the window
  manager's close button) called the app's `should_close` and `close` while the client state
  was borrowed; an app that quits with its last window calls back into the platform there, and
  that borrow panicked ("RefCell already borrowed", exit code 101). The borrow is released
  around both calls.
- `src/platform/linux/x11/window.rs` — a new window's title went only into `WM_NAME` (Latin-1)
  while the title is UTF-8; `_NET_WM_NAME` came only with a later `set_title`. Window managers
  showed "demo — Graphyne" as "demo â€" Graphyne" (openbox cut it at "demo â"). The title is
  set in `_NET_WM_NAME` too when the window is created.
- `Cargo.toml` — `stacksafe` 0.1 → 1: 0.1's macro crate uses `proc-macro-error2`, which
  re-exports the private `proc_macro` crate (future-incompatibility lint E0365, a hard error in
  a coming Rust release). 1.x has the same API and no such dependency.
- `src/taffy.rs` — `minmax(length(0.0), fr(1.0))` relied on float literals falling back to
  `f32` through a `From<f64>` bound (future-incompatibility lint, issue 154024); the literals
  are `f32`.

- `Cargo.toml`, `src/platform/test/dispatcher.rs` — the `test-support` feature (Graphyne's UI
  tests) pulled in `leak-detection` and the `backtrace` crate, which nothing else here needs. It
  no longer turns on `leak-detection`, and the test dispatcher records the waiting future's
  backtrace with `std::backtrace` instead.

- `src/platform/linux/platform.rs` — under WSL (`WSL_DISTRO_NAME`, or WSL interop) web links
  go to Windows' own browser (`wslview`, else `explorer.exe`): the distribution has no browser
  as a rule, and the portal's "Open With…" chooser finds none. Revealing a file or folder
  likewise opens Windows' File Explorer (the path through `wslpath -w`), where the portal found
  no file manager ("No Apps available").

- `src/platform/linux/wayland/client.rs` — a keyboard `Modifiers` or `Key` event before the
  keymap (seen with a virtual keyboard joining the seat) unwrapped the missing keymap and
  panicked; the event is now skipped.

To update gpui: copy the new release over this folder (minus `examples/`, `docs/`), drop the
`[[example]]` tables again and re-apply the changes above.
