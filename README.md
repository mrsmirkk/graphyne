<div align="center">

# Graphyne

**A fast, native code editor written in Rust — with a debugger, Git, a terminal, a database
tool and LuaJIT extensions built in.**

![License: MIT](https://img.shields.io/badge/license-MIT-blue)
![Platform: Windows](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6)
![Linux: beta](https://img.shields.io/badge/Linux%20x64-beta-FCC624)
![macOS: preview](https://img.shields.io/badge/macOS-preview-999999)
![Status: beta](https://img.shields.io/badge/status-beta-orange)
[![Latest release](https://img.shields.io/github/v/release/mrsmirkk/graphyne?include_prereleases&label=release)](https://github.com/mrsmirkk/graphyne/releases)
[![CI](https://github.com/mrsmirkk/graphyne/actions/workflows/ci.yml/badge.svg)](https://github.com/mrsmirkk/graphyne/actions/workflows/ci.yml)
![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-B7410E)

</div>

![Graphyne debugging a Python file: paused at a breakpoint with inline values, call stack and variables](docs/screenshots/debugger-dark.png)

Graphyne is an IDE built from scratch on [GPUI](https://www.gpui.rs) — the GPU-accelerated UI
framework behind the Zed editor — with an "islands" layout inspired by JetBrains Fleet. Every
pixel is drawn on the GPU, every language feature runs off the UI thread, and the whole IDE is a
single portable `.exe`.

> **Beta.** Graphyne is usable for everyday editing, running and debugging, but it is young:
> some planned features are missing (see [Roadmap](#roadmap)). It is developed and tested on
> Windows 10/11. **Linux (x64)** is a beta too: besides CI, it has been used by hand on Ubuntu
> 24.04 (Wayland, under WSL) — editing, Git, run, the terminal, the debugger, the mouse and the
> file chooser. **macOS (Apple Silicon and Intel) builds are previews**: CI builds them, runs the
> tests, debugs a program in every language and starts the IDE on a screen, but they haven't
> been used on a real Mac yet.
> Bug reports and ideas are very welcome.

## Contents

- [Highlights](#highlights)
- [Screenshots](#screenshots)
- [Features](#features)
- [Roadmap](#roadmap)
- [Install](#install)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Extensions](#extensions)
- [Building from source](#building-from-source)
- [Project layout](#project-layout)
- [Code signing](#code-signing)
- [Reporting problems](#reporting-problems)
- [Privacy](#privacy)
- [License](#license)

## Highlights

- **Native and portable** — one ~70 MB executable, no installer, no runtime to install.
- **Run anything with one key** — `Shift+F10` runs the current file in ~20 languages; HTML gets a
  live-reloading preview.
- **Real debugger** — breakpoints, conditions, logpoints, inline values, variables and an
  evaluation console over the Debug Adapter Protocol, for 13 languages: Python, JavaScript /
  TypeScript, Rust, C / C++, Go, Java, Kotlin, Scala, C#, PHP, Ruby, Lua and Dart.
- **Zero-setup Python** — create a `.py` file and Graphyne makes a `.venv` with `debugpy` in it,
  so Run and Debug just work. No Python on the computer? Graphyne offers to install one.
- **Tells you what's missing** — no `g++`, no JDK, no Go? Graphyne says what to install instead of
  failing in the terminal.
- **Code insight in one click** — open a PHP, Ruby, C#, Java, Kotlin or Scala file without a
  language server and Graphyne offers to install one into its own folder.
- **Git, the visual way** — pull, push and branches from the title bar, a branch graph,
  side-by-side diffs with word-level highlights, commits of selected changes only, blame, the
  history of a file or of a few lines, tags, interactive rebase.
- **Databases built in** — SQLite, PostgreSQL and MySQL / MariaDB: a schema browser, an SQL
  console, a fast data grid with editing, export and CSV import, SSH tunnels; passwords stay in
  the system's credential store (the Windows Credential Manager; the macOS Keychain; the Secret
  Service on Linux).
- **HTTP client** — requests written in `.http` files, sent with ▶ or `Ctrl+Enter` from the
  editor; the answer beside them, environments for `{{variables}}`. The files are highlighted,
  complete variables, methods and headers, and underline a variable defined nowhere.
- **Picks up where you left off** — open tabs, cursors, scroll positions, folded code, panels and
  window placement come back on the next launch.
- **Extensible with LuaJIT** — themes, new languages (with tree-sitter highlighting), shortcuts
  and panels, in a sandbox with explicit permissions; installed and updated from the
  [gallery](https://github.com/mrsmirkk/graphyne-extensions) in one click.

## Screenshots

| Side-by-side diff with partial commits (Graphyne Light) | Settings |
| --- | --- |
| ![Side-by-side diff in the light theme](docs/screenshots/diff-light.png) | ![The Settings tab](docs/screenshots/settings-light.png) |

**Databases** — an SQL console with its result grid, and the schema in the Database panel:

![An SQLite database: a query in the SQL console, its result in the data grid and the tables with their columns in the Database panel](docs/screenshots/database-dark.png)

## Features

### Editor
- Syntax highlighting with **tree-sitter for 24 languages**: Rust, Python, JavaScript,
  TypeScript/TSX, Go, C, C++, C#, Java, Kotlin, PHP, Dart, Lua, Ruby, Scala, Swift, HTML, CSS,
  SQL, JSON, TOML, YAML, Bash — more through extensions.
- **Code folding** from the syntax tree (gutter arrows, `Ctrl+-` / `Ctrl+=`), remembered per file.
- **Right-click in the text** for the editor's menu: context actions, Go to Definition, Find
  Usages, Rename, Cut / Copy / Paste / Select All, Comment, Reformat Code, Run and Debug the file —
  each with its shortcut. The caret moves to the click unless it is inside the selection.
- **Find and Replace in Files** (`Ctrl+Shift+F` / `Ctrl+Shift+R`): match case, whole words and
  regular expressions (`$1` in the replacement); the matches grouped by file, each with the
  replacement shown in place; untick files or single matches, then **Replace All**. Open files
  take it as one undo step (`Ctrl+Z`); the others are kept in Local History first.
- **Find and replace in the file** (`Ctrl+F` / `Ctrl+H`): match case, whole words, regular
  expressions with `$1` in the replacement; every match highlighted; replace all as one undo step.
- **Several carets**: `Alt+J` adds the next occurrence, `Alt+Shift+J` drops it,
  `Ctrl+Alt+Shift+J` selects them all, `Alt+click` adds a caret (or removes one); typing, `Backspace`, `Delete`,
  `←` `→` `Home` `End` act on each.
- **Go to Line** (`Ctrl+G`, `line:column`), **Recent Files** (`Ctrl+E`), **Back / Forward**
  through the places you jumped from (`Ctrl+Alt+←` / `→` or `Alt+←` / `→`).
- **Two files side by side**: `Ctrl+\` (or the button at the right of the tabs) moves the tab
  to the other half; tabs can be dragged between the halves and along the tab strip, and the
  divider dragged. A file is open in one half only, so its edits never diverge. The split
  is restored with the session.
- **Local History**: Graphyne keeps a version of a file each time it is opened, saved (saves a
  minute apart are one), changed by another program, renamed, deleted or rolled back — without
  Git. Right-click a file or folder in the tree → **Local History**, or the ☰ menu / Search
  Everywhere: the versions with a diff against now, and **Restore This Version** (undoable;
  deleted files come back). Kept 30 days, up to 300 MB, in Graphyne's state folder, not in
  the project.
- **Soft wrap**: long lines go on in the rows below, indented like the line, with `↑` `↓`
  moving by those rows. On for Markdown and text files (Settings → Editor: off / text files /
  all files); `Alt+Z` or `Alt+Shift+Z` turns it on or off for one file, remembered with the tab.
- **Sticky lines**: while you scroll, the first lines of the functions, classes and blocks the
  top of the editor is in stay at the top, up to 5 (from the syntax tree, so in every language).
  Click one to go to it. Settings → Editor turns them off or changes how many.
- **Markdown preview** (`Ctrl+Shift+V`, or the eye button of a `.md` tab): the file as a page in
  the other half — headings, lists and task lists, tables, quotes and GitHub alerts, code with
  syntax colours, pictures of the project. It changes as you type and scrolls along with the
  editor. Links open: web pages in the browser, other files in Graphyne, `#headings` on the page.
  Web pictures stay links (nothing is downloaded). The preview comes back with the session.
- **Smart selection** (`Ctrl+W` / `Ctrl+Shift+W`), line duplicate / delete / move, toggle comment.
- **Postfix templates**: type `expr.if`, `.for`, `.not`, `.sout` … and press `Tab`.
- **"N usages"** above declarations, **Structure** panel, breadcrumbs in the status bar.
- **Autosave**, a **hex viewer** for binary files. Big files stay light: over 2 MB only the part
  around the view is parsed (highlighting, without Structure, folding or "N usages"); over 16 MB
  a file opens as plain text.
- **Secrets Guard** flags API keys, private keys and tokens before they reach a commit.
- Shortcuts work on **any keyboard layout** (Cyrillic included) — they follow the physical key.

### Language intelligence (LSP)
- Diagnostics, completion with auto-import, documentation on hover (`Ctrl+Q`), go to definition
  (`Ctrl+B`, `F12`, `Ctrl+click`), parameter info (`Ctrl+P`), quick fixes with preview
  (`Alt+Enter`), inlay hints and usage counts, with incremental document sync.
- **Problems** of the whole project (`Alt+6`, or the tab beside the terminals): what the language
  servers report, by file, errors first; a click goes to the line. Rust (cargo check) and Python
  (pyright, set to check every file) cover the whole project, other servers the open files; open
  files without a server add their syntax errors, and possible secrets are listed too.
- **TODO**: every `TODO`, `FIXME`, `HACK`, `XXX` and `BUG` comment of the project, next to Problems,
  looked for again after each save.
- **Rename** (`Shift+F6`) across the project, **Find Usages** (`Alt+F7`) as a list to jump through,
  **Reformat Code** (`Ctrl+Alt+L`; with a selection, only that). Without a language server Rename
  and Find Usages work within the open file.
- Language servers are found on `PATH` automatically: `rust-analyzer`, `pyright` / `basedpyright` /
  `pylsp`, `gopls`, `clangd`, `vtsls` / `typescript-language-server`, `lua-language-server`,
  `dart language-server` and more. Without one, Graphyne still highlights and completes words from
  the file.
- **TypeScript 7** has its language server built in, and Graphyne uses it: the project's own
  TypeScript first (`node_modules`), else a global one (`npm i -g typescript`). A project on
  TypeScript 6 or older keeps `vtsls` / `typescript-language-server`. Servers that report problems
  only when asked (TypeScript 7, Roslyn for C#) are asked after every change.
- **One-click install** for languages whose server rarely comes with the toolchain: open a file and
  a card offers it (or click the ⚡ Smart Mode icon). Graphyne puts the server in its own folder
  (`%APPDATA%\Graphyne\lsp`), not in your global npm / gem / dotnet setup, with pinned versions
  and checked downloads. A server you installed yourself on `PATH` always wins.

  | Language | Server | Needs | Size |
  |---|---|---|---|
  | PHP | intelephense | Node.js | ~150 MB |
  | Ruby | Ruby LSP | Ruby (3.4+ needs no compiler) | ~5 MB |
  | C# | csharp-ls (the version that matches your .NET SDK, 8–11) | .NET SDK | ~100 MB |
  | Java | Eclipse JDT Language Server | Java 21+ | 50 MB download |
  | Kotlin | JetBrains Kotlin LSP (brings its own Java) | — (Windows or Linux x64) | 370 MB download, 1.2 GB |
  | Scala | Metals | Java 17+ | ~180 MB |

  Notes: the Kotlin server knows the standard library only in Gradle / Maven projects; Metals keeps
  `.metals/` in the project (as it does in any editor) and works best with a build (scala-cli,
  sbt, Mill) — single files get types and signatures without one. Ruby LSP doesn't index methods
  defined outside a class.
- Slow servers stay responsive: one completion request at a time per word, requests that are no
  longer needed are cancelled (`$/cancelRequest`). `GRAPHYNE_LSP_TRACE=1` logs the traffic.

### Run
- **One-click Run** (`Shift+F10`) for Rust (Cargo or single files), C/C++, Python, Go,
  JavaScript/TypeScript, C#, Java, Kotlin, PHP, Dart, Lua, Ruby, Scala, Swift and shell scripts —
  each in its own terminal tab. TypeScript runs with Bun, or with Node.js when Bun is not installed.
- **Run configurations** (the list next to ▷): a file run the usual way, or any command
  (`npm run dev`), with arguments (`--port 8000`), environment variables, a `.env` file and a
  working folder. The one picked runs on ▷ / `Shift+F10` in a tab of its own (running it
  again stops the previous run) and is used by Debug (`Shift+F9`) too. Kept in
  `.graphyne/run.json`, so they can go into Git.
- **Tests**: ▶ in the gutter next to each test and each group (a class, a `mod tests`, a
  `describe`) of pytest, `cargo test`, Jest, Vitest and `go test`. A click runs it;
  `Ctrl+Shift+F10` runs the test at the caret, or the whole file when the caret isn't in one.
  The Tests panel at the bottom shows the results as a tree with times, the selected failure
  with a link to its line, and the run's output; **Rerun**, **Rerun Failed** and **Stop**.
  After a run the gutter shows ✓ / ✗. Tests get the picked run configuration's environment
  variables (and `.env`). pytest missing in the project's Python? One click installs it.
  Checked with pytest 9, Jest 30, Vitest 5 and Go 1.27.
- **Debug a test**: right-click its ▶ → **Debug**, or `Ctrl+Shift+F9` for the test at the caret.
  The test runner itself runs under the debugger (pytest under debugpy, `cargo test`'s binary
  under LLDB, Jest / Vitest under js-debug, `go test` under Delve), so breakpoints inside tests
  stop, and the results reach the Tests panel when the session ends. Timeouts are off meanwhile.
- **Live preview** for HTML/CSS: a local server on `127.0.0.1` that reloads the page on every save.
- **Run presets** for auditing and reverse engineering: `cargo audit`, `clippy`, `nmap`,
  `gobuster`, `valgrind`, `strace`, `gdb` (only the installed ones are enabled).
- **Missing toolchain detection**: if the compiler or runtime isn't installed, Graphyne says so —
  with a link and a `winget` command — and shows "`g++` not found" in the status bar. Once it is
  installed, Run and Debug find it without restarting Graphyne (it reads PATH again).

### Debug
- Debug Adapter Protocol client: **breakpoints, conditional breakpoints and logpoints** (remembered
  per project), step over / into / out, pause, restart, **inline variable values**, call stack,
  variables tree and an evaluation console. The program runs in a terminal tab, so it can read input.
- **Debuggers install themselves** on the first debug session (debugpy, js-debug, CodeLLDB,
  Delve, netcoredbg, Xdebug, lua-debug) or are built into Graphyne (the JVM debugger for Java,
  Kotlin and Scala; the bridge to Xdebug for PHP); the language itself must be installed —
  Node.js, Rust, `gcc` / `g++`, Go, a JDK, .NET, PHP, Ruby, Dart — and when it isn't, Debug says
  what to get and where. Python and Lua are the exceptions: Graphyne brings them.
- **Python** via `debugpy` — fully supported and tested. With an interpreter whose environment
  has no debugpy (a system Python, conda, Poetry…), Graphyne uses its own copy, installed once
  per Python version into its folder: nothing is installed into that environment. With no Python
  on the computer, Run / Debug offer **Install Python 3.13** (with uv, about 30 MB, not on PATH
  and not in the registry), then create `.venv` and carry on.
- **JavaScript and TypeScript** on Node.js via Microsoft's `js-debug` — tested with Node 24.
  Graphyne downloads `js-debug` (about 1 MB, checked against a pinned SHA-256) on the first
  debug session; `.ts` files run as is on Node 23.6 or newer. Node's own frames are hidden from the
  call stack.
- **Rust** via [CodeLLDB](https://github.com/vadimcn/codelldb) — tested with Rust 1.99 (MSVC):
  the crate is built with `cargo build` first, then breakpoints, stepping into functions,
  inline values, Rust-aware variables (String, Vec, HashMap, structs) and the evaluation console
  (`p.x + p.y`; LLDB doesn't call methods). Graphyne downloads CodeLLDB (about 50 MB, checked
  against a pinned SHA-256) on the first Rust debug session unless `lldb-dap` or `codelldb` is on
  PATH. Frames of std / core and the program's start-up are hidden from the call stack.
- **C and C++** — tested with GCC 16 (MinGW-w64 / w64devkit): the file is compiled with
  `gcc` / `g++ -g -O0`, then debugged with `gdb` when it speaks DAP (GDB 14+ built with Python),
  otherwise with the same CodeLLDB as Rust — breakpoints, stepping into functions, inline values,
  structs, arrays, `std::string` and `std::vector` elements, and expressions
  (`p.x * p.y + items[2]`). MinGW's and w64devkit's GDB have no Python, so CodeLLDB is used there.
- **Go** via [Delve](https://github.com/go-delve/delve) — tested with Go 1.27: breakpoints,
  stepping into functions, inline values, slices, maps and structs shown as Go types, and
  expressions (`p.X*p.Y + items[2]`, `len(name)`); the program's output appears in the debug
  console. If `dlv` isn't installed, Graphyne builds it once with `go install` (the Go toolchain
  checks the download) into its own folder. The debug build goes to the temp folder, not
  `__debug_bin` in the project.
- **Java** via Graphyne's own JVM debugger (it speaks the JVM's debug protocol, JDWP; nothing to
  download) — tested with JDK 25: the file and the sources of its package tree are compiled with
  `javac -g`, the program runs in a terminal tab. Breakpoints with conditions and logpoints,
  stepping into methods, inline values, records, collections and maps shown by their contents
  (`{a=[1], b=[2, 3]}`), and expressions in the console: variables, fields, `[index]`, methods
  without arguments, arithmetic and comparisons (`point.x * point.y + items.size()`).
- **Kotlin** with the same JVM debugger — tested with Kotlin 2.4: the file is compiled with
  `kotlinc` (with Kotlin's runtime) and debugged like Java; data classes, Kotlin collections and
  properties (`point.x`, `items.size`) in the console.
- **Scala** with the same JVM debugger — tested with Scala 3.10 (scala-cli 1.19): scala-cli
  compiles the file and gives the command that runs it; case classes, Scala collections, variables
  a lambda changes (`total`, not `total$1` in an `IntRef`) and readable frames (`Main.run
  (lambda)`).
- **Dart** via the Dart SDK's own debugger (`dart debug_adapter`) — tested with Dart 3.14:
  breakpoints, stepping into functions, inline values, objects and maps, Dart expressions in the
  console. The program runs in a terminal tab, so it can read input. The SDK's language server
  (`dart language-server`) gives completion, hover and inlay hints with nothing else to install.
- **C#** via [netcoredbg](https://github.com/Samsung/netcoredbg) — tested with .NET 10: a project
  (the nearest `.csproj`) or, with .NET 10, a single `.cs` file is built with `dotnet build`, then
  breakpoints, stepping into methods, inline values, records, collections and C# expressions in
  the console. Graphyne downloads netcoredbg (about 3 MB, checked against a pinned SHA-256) on the
  first C# debug session. The program's output appears in the debug console (netcoredbg can't run
  it in a terminal tab, so it can't read input while debugged). Run uses `dotnet run` the same way.
- **Ruby** via Ruby's own debugger (the `debug` gem, part of Ruby since 3.1) — tested with Ruby 4.0:
  breakpoints, stepping into methods, inline values, structs and hashes, and Ruby expressions in
  the console (`items.keys`). The program runs in a terminal tab, so it can read input.
- **Lua** via [lua-debug](https://github.com/actboy168/lua-debug) — tested with its Lua 5.4:
  breakpoints, stepping into functions, inline values, tables, upvalues and expressions
  (`total + i * 10`). Graphyne downloads lua-debug (about 10 MB, checked against a pinned SHA-256)
  on the first Lua debug session; it brings Lua 5.1–5.5 and LuaJIT, and the program runs on the
  one that matches your Lua (5.4 without one). **No Lua installed?** Run uses Graphyne's Lua 5.4
  from the same package.

### Python projects
- When a Python file appears in a project (or on the first Run / Debug), Graphyne creates `.venv`
  and installs `debugpy`. Run, Debug, the language server **and the built-in terminals** all use
  that interpreter, so `pip install` in a terminal installs into the same environment Run uses
  (terminal tabs opened before `.venv` existed and not used yet restart with it).
- **uv by default**: environments are created and packages installed with
  [uv](https://docs.astral.sh/uv/) — many times faster than pip. If uv isn't installed, Graphyne
  downloads its own copy the first time (about 15 MB, checked against a pinned SHA-256); without
  it, pip does the job. The project stays a normal `.venv` (with pip in it), so pip users can open
  it as usual. Graphyne picks pip instead when pip is set up with its own package source
  (`pip.ini`, `PIP_INDEX_URL`), which uv doesn't read, and offers **Use pip for this project** when
  uv fails to install something. Settings → Run & Debug turns uv off.
- **Interpreter picker** in the status bar (or *Python: Select Interpreter…* in Search Everywhere):
  - the project's virtual environments, every Python the `py` launcher knows, conda environments
    and `python` on PATH, with their versions;
  - **Create / Recreate `.venv` with Python 3.x**, for libraries that don't support the newest
    Python yet (the old `.venv` goes to the Recycle Bin);
  - *Choose python.exe…* for an interpreter elsewhere (Poetry, pyenv, a shared virtualenv);
  - **Install Python 3.x** with uv (into uv's own folder) when a library needs an older Python;
  - **Package manager**: automatic (with the reason for its pick), uv or pip.

  The choices are remembered per project.
- **Install missing packages**: on an import Pyright can't resolve, `Alt+Enter` offers
  *Install package "…"*, which runs uv or pip for the project's interpreter in a terminal tab (common
  name differences are known: `cv2` → `opencv-python`, `PIL` → `pillow`, `yaml` → `pyyaml`, …).
  After pip finishes, the import is checked again by itself.
- The project's packages — `requirements.txt`, or else the `dependencies` of `pyproject.toml`
  (with its `dev` dependency group, as uv does) — are installed into `.venv` after Graphyne
  **asks** (Install / Not now / Don't ask again); it asks again when the list changes, not when
  only the version number does. Projects with `uv.lock` are installed with `uv sync` when uv is
  (exactly the locked versions; packages Graphyne added, such as debugpy, are kept), others with
  the project's package manager. A package that has to be compiled without a C++ compiler gets a
  hint: install Build Tools, or use an older Python the package has ready-made builds for.
- **Poetry, PDM, Pipenv and conda projects** (`poetry.lock` or `[tool.poetry]`, `pdm.lock`,
  `Pipfile`, `environment.yml`) are installed with their own tool after Graphyne asks:
  `poetry install`, `pdm sync`, `pipenv sync --dev`, `conda env create / update` (also mamba or
  micromamba). Graphyne then uses the environment the tool made — wherever it lives — for Run,
  Debug, code analysis and terminals (a conda environment's DLL folders are put on PATH, like
  `conda activate`). Poetry, PDM and Pipenv don't need to be installed: Graphyne runs them through
  uv. conda has to be installed (Miniforge or micromamba).

### Terminal
- Built-in terminal with tabs, scrollback, selection, clickable `file:line` links, and a
  **detachable window** (`Alt+Shift+F12`).
- Choose the shell in Settings: PowerShell 7, Windows PowerShell, Command Prompt, Git Bash or WSL
  (whatever is installed).

### Git
- Changed files and commit from the **Git** tab (also **Commit and Push**); **History** with a
  branch graph.
- **Pull** (`Ctrl+T`), **Push** and **Fetch**. The title bar and the Git tab show how many
  commits there are to push (`↑2`) and to pull (`↓1`). A branch pushed for the first time
  starts tracking the remote one.
- **Branches**: click the branch name in the title bar. Switch, create, delete (an unmerged branch
  asks first), check out a remote branch; type to filter.
- **Merge conflicts**: when a pull (or a rebase, cherry-pick, revert) stops on conflicts, the Git
  tab says so and lists the files marked `C`. Click one for the **merge window**: yours | result |
  theirs, with changes made on one side only already taken; `»` / `«` take a side for each
  conflict (both, one after the other), `↺` undoes it, or accept a whole side. Then
  **Commit Merge** (or **Continue Rebase**), or **Abort**.
- **Rollback**: right-click a changed file. Modified files go back to the last commit; new files
  go to the Recycle Bin.
- **Amend last commit** (a box under the commit message): the checked files go into the last
  commit and / or its message changes. It warns when that commit is pushed already.
- **Stash**: the box button in the Git tab puts every change away (new files too), with an
  optional message. **Stashes** below the changes: Apply, Pop or Drop on hover; click one for its
  files, and a file for its changes side by side. A stash that conflicts with newer commits marks
  the files `C` for the merge window and is kept.
- **A commit's changes**: click a commit in **History** for its message and files; a file shows
  what the commit did to it side by side (`↑` `↓` go through the files).
- **History of a file**: right-click a file in the tree → **Git History**, or Search Everywhere →
  "History of This File" for the file in the editor. The commits that changed it, following
  renames; each shows the file before and after it.
- **History of the selected lines** (`Alt+Shift+H`): only the commits that changed those lines
  (the line with the caret when nothing is selected).
- **Cherry-pick**: right-click a commit in **History** → Cherry-Pick copies it onto the current
  branch (conflicts stop it like a merge: Continue or Abort); Copy Hash is there too.
- **Tags**: right-click a commit in **History** → **New Tag…** (a name, and a message for an
  annotated tag). Tags show as yellow labels in History; the same menu pushes a tag to the
  remote or deletes it here.
- **Interactive rebase**: right-click a commit in **History** → **Interactive Rebase From
  Here…**. The commits from it to the newest, oldest at the top: **Pick** keeps one, **Reword**
  gives it a new first line (the rest of the message stays), **Squash** and **Fixup** join it
  into the commit above (with or without its own message), **Drop** leaves it out; the arrows or
  `Alt+↑` / `Alt+↓` move it (keys `P` `R` `S` `F` `D` set the action). Local changes are put
  away and back. It warns when the commits are on the remote already (a plain push is rejected
  after rewriting them). Conflicts stop it like any rebase: resolve, then Continue or Abort.
  Merges in between aren't rewritten: Graphyne says so instead.
- **Force push**: when a push is refused because you rewrote commits that are on the remote (an
  amend, an interactive rebase), the Git tab offers **Force Push**. It replaces them only if the
  remote still has the commit you last fetched (`--force-with-lease`): when someone else pushed
  in the meantime it stops, and nothing of theirs is lost. Commits someone else pushed that you
  have fetched are never forced over: pull them first.
- **Compare with Current**: the compare button of a branch in the branches popup. A window
  lists the commits only that branch has, the ones only the current branch has, and the files
  that differ; a file shows its two versions side by side (`↑` `↓` go through them).
- **Annotate with Git Blame** (Search Everywhere → "blame"): who last changed each line and
  when, with the commit on hover.
- Pull, push, branch switching, rollback, stash, cherry-pick, tags, rebase, blame and the
  histories run your installed `git`: your credential manager, SSH keys and hooks apply. Reading
  status and history and committing work without it.
- **Side-by-side diff** with changed words highlighted and horizontal scrolling.
- **Partial commits**: tick the blocks to include in the next commit.
- Change markers in the gutter, with a popup to view or roll back a change.

### Databases
- A **Database** panel (right side): connections → tables and views → columns with types and
  primary keys; opened branches are remembered between sessions. **PostgreSQL** and **MySQL /
  MariaDB** servers (host, port, database, user, SSL
  mode, Test Connection; tables of other schemas shown as `schema.table`) and **SQLite**, which is
  built in — opening a `.db` / `.sqlite` file from the project tree adds it.
- **Passwords are kept in the Windows Credential Manager** (on Linux, the desktop's Secret
  Service), never in Graphyne's files.
- **SSH tunnels**: a PostgreSQL or MySQL connection can go through an SSH host (SSH tunnel → On:
  host, port, user, key file, password or the key's passphrase). Graphyne uses Windows' own
  OpenSSH client, so `~/.ssh/config`, your keys and ssh-agent work as in a terminal. New host keys
  are remembered in `~/.ssh/known_hosts`; a changed one stops the connection. The tunnel closes
  with the connection.
- **Lost connections come back**: when the network drops, the computer sleeps or the server
  closes an idle connection, the next query connects again (with a new SSH tunnel) instead of
  failing until a refresh.
- **SQL console** per connection: Run (the ▷ in the title bar) or `Ctrl+Enter` runs the statement
  under the cursor or the selection (scripts too), **Stop** cancels a long query, errors show with the failing statement.
  The console text is kept between sessions.
- **Data grid** for results and tables: virtualized (200,000 rows scroll smoothly), sort by a
  column, resize columns, keyboard navigation, copy a cell; tables show the total row count (the
  server's estimate for very big ones). Exact numbers stay exact: `numeric` / `DECIMAL` values,
  dates, UUIDs, JSON, arrays and binary data are shown as the server stores them.
- **Edit data in the grid**: tables with a primary key are editable — double-click, Enter or just
  type into a cell, set NULL, add and delete rows. Changes are highlighted until **Submit** saves
  them all in one transaction (nothing is saved if a row was changed elsewhere meanwhile) or
  **Revert** drops them.
- **Edit query results** the same way: the result of a plain `SELECT` from one table
  (`SELECT id, name FROM users WHERE age > 20`) is editable when it includes the primary key;
  after Submit the query runs again. Other results — joins, `GROUP BY`, computed columns or
  aliases, views — stay read-only and the result bar says why.
- **Export** results and tables to **CSV, JSON or SQL INSERT** statements; copy a cell or a row.
- **Import CSV** (comma, semicolon or tab separated; UTF-8, UTF-16 or Windows-1251 from a Russian
  Excel, detected automatically): right-click a connection to create a new
  table with guessed column types (whole numbers, decimals, text; `007` stays text; a first `id`
  column of distinct numbers becomes the primary key), or a table to add rows to it, columns
  matched by the header. One transaction: all rows or none.
- Connections and consoles live in Graphyne's own state folder — nothing is written into the
  project.

### HTTP client
- **Requests in `.http` / `.rest` files**, the format of JetBrains' HTTP Client and VS Code's
  REST Client: `### Name` between requests, then `METHOD URL`, headers, a blank line and the body
  (`< ./file.json` sends a file). `# @name`, `# @no-redirect`, a query split over lines and
  `{{variables}}` work; response handlers (`> {% … %}`) are skipped.
- **▶ next to each request**, or `Ctrl+Enter` anywhere in it, sends it. Graphyne uses Windows'
  own curl, in the background.
- **The answer in the bottom panel**: status, time and size; the body with JSON indented and
  highlighted (HTML too), the headers, and the request as it was sent. **Copy Body**,
  **Copy as cURL**, **Send again**, **Go to the request**, and **Stop** for a slow one. The last
  100 answers stay in the list.
- **Variables**: `@host = localhost:8080` lines of the file, or an environment of
  `http-client.env.json` (next to the `.http` file or in a folder above it), chosen at the top
  right of the panel. Secrets go into `http-client.private.env.json`, which wins over it — keep
  that one out of Git. `$shared` holds values for every environment; `{{$uuid}}`,
  `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}` and `{{$env.NAME}}` are made up when
  the request is sent. An unknown variable stops the request before it is sent and says where to
  add it.
- **Editing `.http` files**: methods, URLs, query parameters, headers, `{{variables}}`, `###`
  names and comments in their own colours, JSON bodies highlighted as JSON — in the editor, in
  diffs, in ` ```http ` blocks of Markdown and in the panel's Request and Headers tabs.
  Completion offers the variables after `{{` (the file's own, every environment's and the made-up
  `$` ones), the methods at the start of a request, header names and the common values of
  `Content-Type`, `Accept`, `Authorization` and a few more. A variable defined nowhere is
  underlined before anything is sent, with a hint on hover, and counts as a warning; saving an
  environment file checks again.

### Navigation and workspace
- **File operations in the project tree**: right-click for New File, New Folder, Rename, Delete,
  Copy Path / Copy Relative Path and Reveal in File Explorer (Finder on macOS, the file manager on Linux). Names are typed right in the tree
  (`src/utils/io.py` creates the folders too), `F2` renames, `Delete` moves to the **Recycle Bin**
  after a confirmation, and open tabs follow renamed files and folders. A single click previews a
  file and keeps the keyboard in the tree; a double click moves it to the editor.
- **Keyboard in the project tree**: `↑` / `↓`, `Home` / `End` move the selection, `→` opens a
  folder or steps into it, `←` closes it or steps up to the parent, `Enter` opens a file in the
  editor, `Space` previews it.
- **Drag and drop** in the tree moves files and folders (the target folder is highlighted; open
  tabs follow). Files and folders dropped from Explorer are **copied** into the project.
- A **File menu** (☰ at the left of the title bar): New File / Folder, Open File, Open Folder,
  Save, **Save As**, Save All, Close Tab, Close All Tabs, Close Project, Settings, Exit.
- **Search Everywhere** (`Shift Shift` / `Ctrl+K`) for files, symbols and actions; **Find in
  Files** (`Ctrl+Shift+F`).
- **External Libraries**: the standard library and dependencies (Cargo, Python `site-packages`)
  right in the file tree.
- **Welcome screen** with recent projects, one window per project, **session restore** on launch,
  and **Close Project** to go back to the Welcome screen.
- Windows open at a size that follows the screen and its scaling (maximized on small laptop
  screens), and come back on the monitor they were closed on — shrunk to fit if that screen is
  smaller now.

### Settings
- A native **Settings** tab (`Ctrl+,`), saved to `settings.json`:
  - built-in **Graphyne Dark** and **Graphyne Light** themes, plus themes from extensions;
  - separate **interface, editor and terminal fonts** — any installed font, picked from a
    searchable list;
  - font sizes, usage / inlay hints, autosave and its delay, terminal shell, reopening projects on
    launch, checking for updates, Python project set-up, the extension gallery's catalog;
  - a **Keymap**: about 65 commands with their shortcuts, searchable by name or by keys. Click a
    shortcut to record a new one, `+` adds another, `×` removes it. A shortcut another command
    already uses is flagged, with a button to take it away from there; changed commands can be
    reset one by one or all at once. Menus and the Welcome screen show the shortcuts you set.

## Roadmap

Planned, roughly in this order:

- [ ] **Linux**: try it on more desktops (GNOME and KDE, X11); so far Ubuntu 24.04 on Wayland under WSL.
- [ ] **macOS**: try the preview build on a real Mac.

Have an idea? Open an issue.

## Install

**Installer (recommended):** download `Graphyne-<version>-windows-x64-setup.exe` from the
[Releases](../../releases) page and run it. It installs for you alone (no administrator rights,
`%LOCALAPPDATA%\Programs\Graphyne`) or, if you choose, for everyone (Program Files); the folder
can be changed. It adds Graphyne to the Start menu, optionally to the desktop, to PATH
(`graphyne <folder>` in a terminal, Win+R `graphyne`) and to Explorer's folder menu (**Open with
Graphyne**), and it can be uninstalled from Settings → Apps. Its **language page** gets the
languages you tick ready to use: the missing compiler or runtime through winget (Python, Node.js,
Go, Rust, GCC/GDB and clangd, .NET SDK, a JDK, Scala CLI, PHP, Ruby, Dart, lua-language-server; the
Kotlin compiler from JetBrains), then the debugger and the language server. What is already
installed is kept; run the installer again to add languages. The same is available as
`graphyne --install-tools python,rust,…`.

**Portable:** download `Graphyne-<version>-windows-x64.zip`, unpack it anywhere and run
`graphyne.exe` (from a USB stick too).

**32-bit Windows (experimental):** the same as `…-windows-x86-setup.exe` and `…-windows-x86.zip`.
It's checked like the x64 build, but on 64-bit Windows only, and a release may come without it
(when its checks fail, the rest is released and 32-bit Graphyne stays on its version). On 64-bit
Windows use the x64 build (the x86 one runs there too, with the same tools). On 32-bit Windows
the editor, Git, the terminal, databases, Run and most languages work; the debuggers and servers
that have no 32-bit build aren't available there: CodeLLDB (C, C++, Rust), netcoredbg (C#), the
Lua debugger and the Kotlin server. The language page installs what winget has in 32 bits.

Graphyne keeps its own data in `%APPDATA%\Graphyne` (settings, recent projects, session, the
tools it downloads) and `~/.config/graphyne` (extensions' settings, your `init.lua`); in a project
it only adds `.graphyne/` (breakpoints) and, for Python, `.venv`.

**"Windows protected your PC" / "Unknown publisher":** Graphyne isn't [code-signed](#code-signing)
yet, so SmartScreen warns the first time you run a downloaded installer or `graphyne.exe`. Click **More
info → Run anyway**. For the zip you can unblock it before unpacking instead: right-click →
**Properties** → tick **Unblock** (or `Unblock-File Graphyne-<version>-windows-x64.zip` in
PowerShell).

You can also start it with a folder: `graphyne.exe "C:\path\to\project"`, or drop a folder onto
`graphyne.exe` in Explorer.

**Updates:** Graphyne looks for a newer release here at start and twice a day, and a card offers
it. **Update** downloads the package, checks it against the SHA-256 GitHub lists for it and puts it
over the copy you run (your settings live elsewhere and plugins you installed stay); **Restart
now** saves your files and reopens your projects in the new version. An installed copy gets the
new installer instead, which **Restart now** runs silently over it (an all-users install asks for
administrator rights). **Check for Updates…** is in
the ☰ menu; Settings → Startup turns the automatic check off. A copy built from source (running
from `target/`) only points to the release.

**macOS (preview):** download `Graphyne-<version>-macos-arm64.zip` (Apple Silicon) or
`…-macos-x64.zip` (Intel), unpack it and move `Graphyne.app` to Applications. The app isn't
notarized by Apple, so the first start is refused ("Apple could not verify…"): open **System
Settings → Privacy & Security** and click **Open Anyway** next to Graphyne (or, in Terminal,
`xattr -dr com.apple.quarantine /Applications/Graphyne.app`). Shortcuts use Cmd where Windows
uses Ctrl (Quick Documentation is F1, as Cmd+Q quits; in the terminal Cmd+C / Cmd+V copy and
paste, and Ctrl+C always goes to the program). Graphyne keeps its data in
`~/Library/Application Support/Graphyne`, extensions and their settings in `~/.config/graphyne`,
passwords in the Keychain. Updates work as on Windows: **Update** swaps the whole
`Graphyne.app` for the new one (Graphyne must be able to write where the app is, e.g.
Applications). macOS 11 or newer.

**Linux (beta, x64, glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 and later):**
- **Ubuntu, Debian, Mint:** `Graphyne-<version>-linux-x64.deb` — open it with the software
  installer or run `sudo apt install ./Graphyne-<version>-linux-x64.deb`. apt brings the libraries
  it needs; Graphyne goes to `/opt/graphyne`, the application menu and PATH (`graphyne <folder>`).
  **Update** downloads the next `.deb` and **Restart now** installs it (the system asks for your
  password); `sudo apt remove graphyne` removes it.
- **Any distribution:** `Graphyne-<version>-linux-x64.AppImage` — one file: make it executable
  (`chmod +x`, or Properties → Allow executing) and run it. **Update** replaces the file with the
  new one. Needs FUSE 3, which desktops have (`fuse3`).
- **Portable:** `Graphyne-<version>-linux-x64.tar.gz` — unpack anywhere and run `./graphyne`;
  `install-desktop-entry.sh` adds it to the menu. Needs the libraries listed under
  [Building from source](#building-from-source).

With the `.deb` and the AppImage, extensions you install go to `~/.config/graphyne/plugins` (the
program's own folder is read-only); the ones Graphyne comes with are copied there.

**Requirements:** Windows 10 or 11 (x64; or Windows 10 32-bit with the x86 build) with a DirectX 11 GPU. JetBrains Mono and Inter are built
in, so nothing needs to be installed for them. For language features, run and debug,
install the toolchains you use (Python, Rust, Node.js, …) and their language servers — Graphyne
tells you when something is missing.

**Start-up and the GPU:** on a laptop with two GPUs Graphyne draws with the integrated one when
the screen is connected to it: the window is up in about 0.2 s instead of 0.45 s (waking the
discrete GPU's driver is the slowest part of starting), and the discrete GPU can stay asleep. To
use the discrete GPU, choose **High performance** for `graphyne.exe` in Windows Settings →
Display → Graphics, or set `GRAPHYNE_GPU=high` (`low` forces the integrated GPU, `default` keeps
Windows' order). `GRAPHYNE_STARTUP_TRACE=1` prints where start-up time goes.

## Keyboard shortcuts

| Action | Shortcut |
| --- | --- |
| Search Everywhere | `Shift Shift`, `Ctrl+K` |
| All actions | `Ctrl+Shift+O` |
| Find in Files / Replace in Files | `Ctrl+Shift+F` / `Ctrl+Shift+R` |
| Project tree: rename / delete to the Recycle Bin | `F2` / `Delete` |
| Project tree: move / open or close a folder / open a file | `↑` `↓` / `→` `←` / `Enter` |
| New file / open file | `Alt+Insert` / `Ctrl+O` |
| Settings | `Ctrl+,` |
| Run current file | `Shift+F10` (or `Ctrl+R`) |
| Run / debug the test at the caret (or the file's tests) | `Ctrl+Shift+F10` / `Ctrl+Shift+F9` |
| Debug / continue / step over / into / out / stop | `Shift+F9` / `F9` / `F8` / `F7` / `Shift+F8` / `Ctrl+F2` |
| Toggle breakpoint / edit condition or logpoint | `Ctrl+F8` (or click the line number) / `Ctrl+Shift+F8` |
| Go to definition / documentation / parameters | `Ctrl+B`, `F12` / `Ctrl+Q` / `Ctrl+P` |
| Quick fixes | `Alt+Enter` |
| SQL console: run statement / selection | `Ctrl+Enter` |
| HTTP client: send the request at the caret (`.http` files) | `Ctrl+Enter` (or ▶ next to it) |
| Find / replace in the file, next / previous match | `Ctrl+F` / `Ctrl+H`, `F3` / `Shift+F3` |
| Go to line, recent files | `Ctrl+G`, `Ctrl+E` |
| Split: move the tab to the other half | `Ctrl+\` |
| Markdown preview to the side | `Ctrl+Shift+V` |
| Soft wrap on / off for this file | `Alt+Z` (also `Alt+Shift+Z`: the NVIDIA overlay often takes `Alt+Z`) |
| Back / forward | `Ctrl+Alt+←` / `Ctrl+Alt+→` (also `Alt+←` / `Alt+→`) |
| Rename, find usages, reformat code | `Shift+F6`, `Alt+F7`, `Ctrl+Alt+L` |
| Git: pull | `Ctrl+T` (push, fetch, branches and blame: Search Everywhere, or bind them in Keymap) |
| Git: history of the selected lines | `Alt+Shift+H` |
| Add next occurrence / remove it / select all (several carets) | `Alt+J` / `Alt+Shift+J` / `Ctrl+Alt+Shift+J`; `Alt+click` adds a caret |
| Extend / shrink selection | `Ctrl+W` / `Ctrl+Shift+W` |
| Fold / unfold block (all: add `Shift`) | `Ctrl+-` / `Ctrl+=` |
| Toggle comment, duplicate line, delete line | `Ctrl+/`, `Ctrl+D`, `Ctrl+Shift+K` |
| Move line up / down | `Alt+Shift+↑` / `Alt+Shift+↓` |
| Terminal: show / new tab / detach | `Ctrl+J` / `Ctrl+Shift+T` / `Alt+Shift+F12` |
| Problems of the project | `Alt+6` |
| Left / right panel | `Ctrl+1` / `Ctrl+Alt+B` |
| Next / previous tab, close tab | `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Ctrl+F4` |
| Save / save as / save all | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+Alt+S` |

Another program can take a shortcut for the whole system (`Ctrl+Alt+L` often is, by screen
lockers and chat apps); then it never reaches Graphyne. Give the command other keys in
**Settings → Keymap**.

## Extensions

An extension is a folder in `plugins\` next to `graphyne.exe` with a `plugin.json` and an
`init.lua`. Graphyne picks up new and changed extensions immediately — no restart. The
**Plugins** page (the `+` in the left panel, or the main menu ⚙) lists them, turns them on and off
and manages their permissions.

**The Gallery** tab of that page lists the extensions of the catalog at
[mrsmirkk/graphyne-extensions](https://github.com/mrsmirkk/graphyne-extensions) — what each asks
for (`native` in red), its size and source — with **Install** and a search. Graphyne downloads the
package for this computer, checks it against the SHA-256 in the catalog and its `plugin.json`
against the entry (the same name, version and permissions), then shows what it asks for before
anything is installed. Newer versions of installed extensions are looked for at start and twice a
day (Settings → Check for updates): a dot on the ⚙, "updates for …" next to Plugins in its menu,
**Update to …** on the extension's card. An update that asks for nothing new goes in at once; one
that asks for a new permission is shown first, the new permission marked and off. A grammar
library in use is set aside, and its new version is loaded after a restart (**Restart now**). A
Graphyne update never takes back an extension updated since. Settings → **Extension gallery**
points Graphyne at another catalog in the same format (a team's own); adding an extension to ours
is a pull request — see its README.

**Install from file…**, **From folder…** and **From URL…** on that page install one from a `.zip`
(a download of the folder, a GitHub "Download ZIP" too), a folder or the https address of a `.zip`:
Graphyne shows its name, version, author and the permissions it asks for — all off unless you tick
them — and copies it in only when you click Install. Installing it again updates it (the old
version goes to the Recycle Bin; what you allowed stays).

```lua
-- plugins/hello/init.lua
graphyne.keymap.set("editor", "ctrl-alt-d", function()
  graphyne.buffer.insert(os.date("%Y-%m-%d"))
end)

graphyne.themes.register({
  name = "Midnight",
  ui = { canvas = "#0b0e14", island = "#11151c", accent = "#7aa2f7" },
  syntax = { keyword = "#bb9af7", string = "#9ece6a" },
})
```

Extensions can add **themes**, **languages** (file types, comment syntax, a language server, a run
command and a tree-sitter grammar for highlighting), **shortcuts**, **panel tabs** and commands that
edit the open file. They run in a LuaJIT sandbox: no `os.execute`, `io.popen`, FFI or `debug`, and
`require` only sees the extension's own folder — anything more (`os`, `io`, `ffi`, or loading a
native grammar library) needs a permission the user grants on the Plugins page.

Two examples ship with Graphyne and are in the gallery: the **Nord** theme and the **Zig**
language with a tree-sitter grammar — see [`extensions/`](extensions) and the
[extension guide](extensions/README.md).

Your own `~/.config/graphyne/init.lua` runs at start-up and on every save, with the full Lua API and
no sandbox.

## Building from source

**Prerequisites (Windows):**
- Rust **1.88 or newer** with the MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`).
- Visual Studio 2022 Build Tools with the **"Desktop development with C++"** workload (LuaJIT,
  libgit2 and the tree-sitter grammars are compiled from C).

```powershell
cargo build --release          # → target\release\graphyne.exe
cargo test --workspace         # unit tests of all crates, and the UI tests
```

The UI tests (`crates/graphyne-ui/src/ui_tests/`) open project windows in GPUI's test platform:
no screen and no GPU, keys and clicks through the real keymap and views, then they check the
views and the files on disk: editing, files and tabs, search and replace, Git commits, Settings,
an SQLite console and a run configuration. They start no language servers or plugins (and a
shell only where a test runs one), keep their state in the system temp folder, and the tests that
change settings run one at a time.

> If the build of LuaJIT fails with *"'minilua' is not recognized"*, your environment sets
> `NoDefaultCurrentDirectoryInExePath` (some shells and tools do). Remove it for the build:
> `Remove-Item Env:NoDefaultCurrentDirectoryInExePath`.

**Release package:** `powershell -ExecutionPolicy Bypass -File packaging\package-windows.ps1`
builds the release, compiles the example extensions' grammars, and writes
`dist\Graphyne-<version>-windows-x64.zip` with the license, third-party notices and a user guide.
`packaging\package-extension.ps1 -Name zig` packages one example extension for the gallery
(`dist\extensions\`, with its SHA-256 and what goes into the catalog entry).

The C runtime is linked statically (`.cargo/config.toml`), so the executable runs without the
Visual C++ Redistributable.

**Prerequisites (Linux):** Rust 1.88 or newer, a C compiler and the development files
GPUI and the database drivers link against. On Debian / Ubuntu:

```bash
sudo apt install build-essential pkg-config libfontconfig-dev libfreetype-dev libwayland-dev \
    libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libssl-dev libvulkan1
cargo build --release          # → target/release/graphyne
```

Graphyne draws with Vulkan: the graphics driver must provide it (Mesa's `mesa-vulkan-drivers`
does for Intel and AMD; also software rendering, slowly), `libxkbcommon-x11` (the `.deb` brings
it; for the AppImage or the tar.gz on a minimal Ubuntu or Debian, `libxkbcommon-x11-0`), and `curl`
for updates and the tools Graphyne downloads (not always on Ubuntu Desktop).
On Linux it keeps its data in `~/.local/share/graphyne` and extensions' settings in `~/.config/graphyne`; passwords go to the
desktop's Secret Service (GNOME Keyring, KWallet). `packaging/package-linux.sh` writes
`dist/Graphyne-<version>-linux-x64.tar.gz`, and with `dpkg-dev` and
[appimagetool](https://github.com/AppImage/appimagetool) also the `.deb` and the `.AppImage`;
`install-desktop-entry.sh` inside the tar.gz adds Graphyne to the application menu. The *Linux
package* workflow in Actions builds all three on Ubuntu 22.04 (glibc 2.35 or newer). It also runs under WSLg on Windows 11:
the `.deb` on Ubuntu 24.04 (with `mesa-vulkan-drivers`, `gnome-keyring` and
`xdg-desktop-portal-gtk`) was checked with editing, Git, run, the terminal, the Python debugger,
the mouse and the file chooser. In WSL, links (Report a Problem, release pages) open in Windows'
browser and Reveal in File Manager in Windows' File Explorer.

**Prerequisites (macOS, preview):** Rust 1.88 or newer and Xcode (GPUI compiles its Metal
shaders with it; on Xcode 26 also `xcodebuild -downloadComponent MetalToolchain`).
`cargo build --release` gives `target/release/graphyne`; `packaging/package-macos.sh arm64`
(or `x64`, with `brew install librsvg` for the icon) builds `Graphyne.app` and
`dist/Graphyne-<version>-macos-<arch>.zip`, signed ad hoc only. The *macOS package* workflow in
Actions builds both.

### Making a release

1. Raise `version` in [`Cargo.toml`](Cargo.toml) (and the first line of
   [`packaging/README.md`](packaging/README.md)), and write what users should know in
   `packaging/release-notes/v<version>.md` (see the [earlier ones](packaging/release-notes)).
   Commit to `main`.
2. Actions → **Release** → Run workflow. It builds every package (Windows installer and zip,
   macOS arm64 and x64, Linux x64), puts them in a draft release, checks those same files on clean
   Windows, macOS and Linux machines (first start, main paths, updating through the card, the
   installer) and publishes the release only when every check passed. The tag is made then; a
   version with a `-` (`0.2.0-beta.1`) is a pre-release. With **publish** off it stops at the
   draft.

## Project layout

| Path | What it is |
| --- | --- |
| [`crates/graphyne`](crates/graphyne) | The executable (entry point, icon, Windows resources). |
| [`crates/graphyne-ui`](crates/graphyne-ui) | The GPUI front end: workspace, editor, panels, terminal view, debugger UI, settings, plugins page. |
| [`crates/graphyne-core`](crates/graphyne-core) | UI-independent core: text buffer, languages, run plans, sessions, settings, Python environments, toolchain checks, project search, Secrets Guard, the HTTP client. |
| [`crates/graphyne-syntax`](crates/graphyne-syntax) | tree-sitter parsing, highlighting, outline, folding, selection expansion. |
| [`crates/graphyne-lsp`](crates/graphyne-lsp) | Language Server Protocol client and the server registry. |
| [`crates/graphyne-dap`](crates/graphyne-dap) | Debug Adapter Protocol client and adapter set-up. |
| [`crates/graphyne-terminal`](crates/graphyne-terminal) | Terminal emulation (alacritty_terminal) on a pseudo-console. |
| [`crates/graphyne-git`](crates/graphyne-git) | Git through libgit2: status, history graph, diffs, partial commits. |
| [`crates/graphyne-lua`](crates/graphyne-lua) | The LuaJIT extension host: sandbox, permissions, API. |
| [`third_party/gpui`](third_party/gpui) | GPUI 0.2.2 with a few Windows and Linux fixes ([what changed](third_party/gpui/GRAPHYNE-CHANGES.md)). |
| [`third_party/xattr`](third_party/xattr) | xattr 0.2.3 (needed by GPUI on Linux), fixed to build with today's libc ([what changed](third_party/xattr/GRAPHYNE-CHANGES.md)). |
| [`extensions`](extensions) | Example extensions (Nord theme, Zig language). |
| [`assets`](assets) | App icon, UI / file icons and the built-in fonts. |
| [`packaging`](packaging) | Release scripts (Windows installer and zip, Linux tar.gz, .deb and AppImage, macOS app) and the user guide shipped in them. |

## Code signing

Releases aren't code-signed yet (see [Install](#install) for what Windows says the first time).
Signing will come once the project qualifies for a free open-source signing programme.

What you download is what this repository's public source builds: every package is built,
checked and published by the [Release workflow](.github/workflows/release.yml) on GitHub's
runners, never on a developer's machine, and the release page lists each file's SHA-256 (GitHub
shows the same digest next to each file).

## Reporting problems

**Report a Problem…** in the ☰ menu (or Search Everywhere) opens a new
[GitHub issue](https://github.com/mrsmirkk/graphyne/issues/new/choose) in your browser with
Graphyne's version and your system already filled in; nothing is sent until you submit it there.
Ideas and requests are welcome the same way.

## Privacy

Graphyne collects no data about you or your use of it: there is no telemetry, no account and no
analytics. It only goes online for these, and sends nothing but the request itself:

- **Update check:** at start and twice a day it reads the list of releases from GitHub
  (`api.github.com`); Settings → Startup turns it off. **Update** downloads the release from
  GitHub.
- **Tools you use:** the first time a language needs its debugger, language server or `uv`,
  Graphyne downloads it from its publisher (GitHub, Open VSX, Eclipse, JetBrains, PyPI and the
  like) or runs the language's own package manager. The installer's language page does the same,
  through winget, for the languages you tick.
- **Extensions:** the Plugins page reads the extension catalog from GitHub when you open it, and
  downloads an extension when you install one.
- **Report a Problem:** opens a GitHub page in your browser; Graphyne itself sends nothing.
- **Your own work:** Git remotes, databases, schemas for TOML and JSON files
  (`json.schemastore.org`) and whatever your programs, terminals and extensions do.

Settings, sessions, passwords (in the system's credential store) and everything else stay on your
computer.

## License

Graphyne is released under the [MIT License](LICENSE).

It bundles third-party components under their own licenses: **GPUI** (Apache-2.0, © Zed
Industries, vendored with small changes), **Lucide** icons (ISC), **Material Icon Theme** file icons
(MIT), **JetBrains Mono** and **Inter** fonts (SIL OFL 1.1), and many Rust crates — the release
zip lists them all in `THIRD-PARTY-NOTICES.md`.

Graphyne is an independent project. It is not affiliated with or endorsed by JetBrains or Zed
Industries; "Fleet" is a trademark of JetBrains s.r.o.
