#!/usr/bin/env bash
# The macOS package on a clean Mac, the way a new user meets it: the zip from a release (checked
# against the SHA-256 GitHub lists and the .sha256 file) or a freshly built one, marked as
# downloaded (quarantine), unpacked, Graphyne.app moved to /Applications and allowed to run the
# way the README says (xattr -dr com.apple.quarantine), then started through LaunchServices
# (`open`, as from Finder) with nothing set up. The main paths with a screenshot each: Welcome, a
# project, Go to File, Run, the terminal, Settings, Plugins, Cmd+Q and the session coming back.
# Results go to <out-dir>; the run fails when Graphyne exits early or a step's check doesn't hold.
#   macos-release-smoke.sh --tag v0.1.0-alpha.23 <out-dir>
#   macos-release-smoke.sh --package dist/Graphyne-…-macos-arm64.zip <out-dir>
set -uo pipefail
repo="mrsmirkk/graphyne"
mode="$1" source="$2"
mkdir -p "$3"
out="$(cd "$3" && pwd)"
work="$(mktemp -d)"
results=()
failed=0
report() { # step ok note
    local mark="✅"; [[ "$2" == 1 ]] || { mark="❌"; failed=$((failed + 1)); }
    results+=("| $1 | $mark | $3 |")
    echo "$([[ "$2" == 1 ]] && echo PASS || echo FAIL) $1 $3"
}
case "$(uname -m)" in arm64) arch=arm64 ;; *) arch=x64 ;; esac

# ---------------------------------------------------------------- the package
if [[ "$mode" == "--tag" ]]; then
    tag="$source"
    [[ -n "$tag" ]] || tag="$(gh api "repos/$repo/releases?per_page=1" --jq '.[0].tag_name')"
    version="${tag#v}"
    name="Graphyne-$version-macos-$arch.zip"
    gh release download "$tag" -R "$repo" -p "$name" -p "$name.sha256" -D "$work" || { report "Download $name" 0 "not in release $tag"; exit 1; }
    pkg="$work/$name"
    listed="$(gh api "repos/$repo/releases/tags/$tag" --jq ".assets[] | select(.name == \"$name\") | .digest" | sed 's/^sha256://')"
else
    pkg="$(cd "$(dirname "$source")" && pwd)/$(basename "$source")"
    name="$(basename "$pkg")"
    version="$(echo "$name" | sed -E 's/^Graphyne-(.*)-macos-(arm64|x64)\.zip$/\1/')"
    listed=""
fi
hash="$(shasum -a 256 "$pkg" | cut -d' ' -f1)"
file="$(cut -d' ' -f1 < "$pkg.sha256" 2>/dev/null)"
size="$(du -m "$pkg" | cut -f1)"
if [[ -n "$listed" ]]; then
    report "Download $name (${size} MB)" "$([[ "$hash" == "$listed" && "$hash" == "$file" ]] && echo 1 || echo 0)" "SHA-256 $hash; GitHub lists $listed, .sha256 has $file"
else
    report "Package $name (${size} MB)" "$([[ "$hash" == "$file" ]] && echo 1 || echo 0)" "SHA-256 $hash; .sha256 has $file"
fi

# As from a browser: the zip is quarantined, and unpacking passes that on to the app (as the
# Archive Utility does).
qtn="0083;$(printf '%x' "$(date +%s)");Safari;$(uuidgen)"
xattr -w com.apple.quarantine "$qtn" "$pkg"
ditto -x -k "$pkg" "$work/unpacked"
xattr -r -w com.apple.quarantine "$qtn" "$work/unpacked/Graphyne.app"
app=/Applications/Graphyne.app
rm -rf "$app" 2>/dev/null || sudo rm -rf "$app"
mv "$work/unpacked/Graphyne.app" /Applications/ 2>/dev/null || sudo mv "$work/unpacked/Graphyne.app" /Applications/
bin="$app/Contents/MacOS/graphyne"
plist_version="$(defaults read "$app/Contents/Info.plist" CFBundleVersion 2>/dev/null)"
report "Unpack and move to /Applications" "$([[ -x "$bin" && "$plist_version" == "$version" ]] && echo 1 || echo 0)" "Info.plist version $plist_version; $(lipo -archs "$bin" 2>/dev/null) on $(uname -m), macOS $(sw_vers -productVersion)"
[[ -x "$bin" ]] || exit 1
(cd "$app" && find . -type f | sort) > "$out/package.txt"
report "Licences in the package" "$(grep -q "JetBrains Mono 2.304 and Inter 4.1" "$app/Contents/Resources/THIRD-PARTY-NOTICES.md" && echo 1 || echo 0)" "THIRD-PARTY-NOTICES.md lists the fonts"
sig="$(codesign --verify --deep --strict "$app" 2>&1)"
report "Signature intact (ad hoc)" "$([[ -z "$sig" ]] && echo 1 || echo 0)" "${sig:-codesign --verify --deep --strict: valid}"
# Not notarized: Gatekeeper refuses it while it is quarantined (the README says what to do).
gk="$(spctl --assess --type execute "$app" 2>&1 | tr '\n' ' ')"
echo "Gatekeeper: $gk"
xattr -dr com.apple.quarantine "$app" 2>/dev/null || sudo xattr -dr com.apple.quarantine "$app"
left="$(xattr -lr "$app" | grep -c com.apple.quarantine)"
report "Allowed as the README says (xattr -dr com.apple.quarantine)" "$([[ "$left" == 0 ]] && echo 1 || echo 0)" "Gatekeeper before: ${gk:-accepted}"

# ---------------------------------------------------------------- driving the window
shot() { screencapture -x "$out/$1.png"; }
title() { osascript -e "tell application \"System Events\" to get name of every window of (first process whose unix id is $1)" 2>/dev/null; }
front() { osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $1) to true" >/dev/null 2>&1; sleep 1; }
# System Events keys: keystroke <text> [modifiers] [pause], keycode <code> [modifiers] [pause].
using() { [[ -n "$1" ]] && printf ' using {%s}' "$1"; }
keystroke() { osascript -e "tell application \"System Events\" to keystroke \"$1\"$(using "${2:-}")" || report "Keys: $1" 0 "osascript failed"; sleep "${3:-1.5}"; }
keycode() { osascript -e "tell application \"System Events\" to key code $1$(using "${2:-}")" || report "Keys: code $1" 0 "osascript failed"; sleep "${3:-1.5}"; }
alive() { kill -0 "$1" 2>/dev/null || { report "$2" 0 "graphyne exited (see $3.log)"; return 1; }; }
start() { # log args…  (through LaunchServices, as from Finder or the Dock)
    local log="$1"; shift
    local opts=(-n -a "$app" --env RUST_LOG=info --env GRAPHYNE_STARTUP_TRACE=1 --stdout "$out/$log.out" --stderr "$out/$log.log")
    if [[ $# -gt 0 ]]; then open "${opts[@]}" --args "$@"; else open "${opts[@]}"; fi
    pid=""
    for _ in $(seq 30); do pid="$(pgrep -n -f "$bin")" && break; sleep 1; done
    for _ in $(seq 30); do [[ -n "$(title "$pid")" ]] && break; kill -0 "$pid" 2>/dev/null || break; sleep 1; done
    sleep 4
    front "$pid"
}
stop() { kill "$1" 2>/dev/null; for _ in $(seq 10); do kill -0 "$1" 2>/dev/null || return; sleep 1; done; kill -9 "$1" 2>/dev/null; }

# A project: Python and Rust files, a git repository.
demo="$work/demo"
mkdir -p "$demo/src"
printf "# Graphyne release check\nname = 'macOS'\nfor i in range(3):\n    print(f'Hello from {name} #{i}')\n" > "$demo/hello.py"
printf 'fn main() {\n    println!("Hello from Rust");\n}\n' > "$demo/src/main.rs"
printf '# Demo\n\nA project for the release check.\n' > "$demo/README.md"
git -C "$demo" init -q && git -C "$demo" add . && git -C "$demo" -c user.name=ci -c user.email=ci@example.invalid commit -qm init

# 1. First start: Welcome.
start welcome
if alive "$pid" "First start (Welcome)" welcome; then
    shot 01-welcome
    t="$(title "$pid")"
    report "First start (Welcome)" "$([[ "$t" == *Welcome* ]] && echo 1 || echo 0)" "window: $t"
fi
stop "$pid"
sleep 1

# Extensions are copied out of the (read-only once signed) bundle into ~/.config/graphyne/plugins.
seeded="$(ls "$HOME/.config/graphyne/plugins" 2>/dev/null | tr '\n' ' ')"
report "Example extensions in ~/.config/graphyne/plugins" "$([[ "$seeded" == *zig* && "$seeded" == *nord-theme* ]] && echo 1 || echo 0)" "${seeded:-none}"

# 2. A project window, Go to File, Run, the terminal, Settings, Plugins.
start project "$demo"
if alive "$pid" "Project window" project; then
    shot 02-project
    t="$(title "$pid")"
    first="$(grep -h "first frame drawn" "$out/project.log" | head -n 1 | tr -s ' ')"
    report "Project window" "$([[ "$t" == *demo* ]] && echo 1 || echo 0)" "window: $t; ${first:-no first-frame line}"

    keystroke k "command down" 1; keystroke hello.py "" 1; keycode 36 "" 2.5
    shot 03-editor
    alive "$pid" "Go to File" project && report "Go to File (Cmd+K) opens hello.py" 1 "see 03-editor.png"

    keycode 109 "shift down" 8
    shot 04-run
    alive "$pid" "Run" project && report "Run hello.py (Shift+F10)" 1 "see 04-run.png"
    # The .venv Graphyne made has the Python a terminal runs: python3 on PATH (Graphyne started
    # from Finder doesn't get the shell's PATH by itself).
    for _ in $(seq 90); do [[ -f "$demo/.venv/pyvenv.cfg" ]] && break; sleep 1; done
    venv="$(sed -n 's/^version[^=]*= *//p' "$demo/.venv/pyvenv.cfg" 2>/dev/null | head -n 1)"
    path_py="$(python3 --version 2>&1 | cut -d' ' -f2)"
    report ".venv made from python3 on PATH" "$([[ -n "$venv" && "$venv" == "$path_py" ]] && echo 1 || echo 0)" ".venv ${venv:-none}, python3 on PATH $path_py ($(command -v python3))"

    keystroke j "command down" 1.5; keystroke j "command down" 3
    keystroke "echo graphyne-terminal-ok" "" 1; keycode 36 "" 2.5
    shot 05-terminal
    alive "$pid" "Terminal" project && report "Terminal (Cmd+J)" 1 "see 05-terminal.png"

    keystroke , "command down" 2.5
    shot 06-settings
    alive "$pid" "Settings" project && report "Settings (Cmd+,)" 1 "see 06-settings.png"

    keycode 53 "" 0.5
    keystroke o "command down, shift down" 1.5; keystroke Plugins "" 1; keycode 36 "" 2.5
    shot 07-plugins
    alive "$pid" "Plugins" project && report "Plugins page" 1 "see 07-plugins.png"

    # Cmd+Q quits (Quick Documentation is F1 on macOS); the session is saved.
    keycode 53 "" 0.5
    front "$pid"
    keystroke q "command down" 4
    if kill -0 "$pid" 2>/dev/null; then
        report "Quit (Cmd+Q)" 0 "still running"
        stop "$pid"
    else
        report "Quit (Cmd+Q)" 1 "exited"
    fi
fi
sleep 1

# The project's layout and the session are kept in ~/Library/Application Support/Graphyne.
data="$HOME/Library/Application Support/Graphyne"
kept="$(cd "$data" 2>/dev/null && find . -type f | sed 's|^\./||' | sort | head -n 12 | tr '\n' ' ')"
report "Data folder" "$([[ -f "$data/session.json" ]] && echo 1 || echo 0)" "~/Library/Application Support/Graphyne: $kept"
# Go to File really opened hello.py: the project's saved layout has it as a tab.
report "hello.py open when the project closed" "$(grep -qsE '[/"]hello\.py"' "$data"/projects/demo-*.json && echo 1 || echo 0)" "tabs: $(grep -hoE '"path": *"[^"]*"' "$data"/projects/demo-*.json 2>/dev/null | sed 's|.*/||; s|"||g' | tr '\n' ' ')"

# 3. A start without arguments reopens the project.
start reopen
if alive "$pid" "Session restored" reopen; then
    shot 08-reopened
    t="$(title "$pid")"
    report "Session restored" "$([[ "$t" == *demo* ]] && echo 1 || echo 0)" "window: $t"
fi
stop "$pid"

# The fonts that ship inside Graphyne are the ones used.
fonts="$(grep -h "fonts: interface" "$out/welcome.log" | head -n 1)"
report "Bundled fonts used (Inter, JetBrains Mono)" "$([[ "$fonts" == *"interface Inter, code JetBrains Mono"* ]] && echo 1 || echo 0)" "${fonts:-no fonts line}"

# Errors and panics in the logs.
grep -HE "panicked| ERROR " "$out"/welcome.log "$out"/project.log "$out"/reopen.log > "$out/log-errors.txt"
report "No panics or errors in the logs" "$([[ ! -s "$out/log-errors.txt" ]] && echo 1 || echo 0)" "$(wc -l < "$out/log-errors.txt" | tr -d ' ') lines"

{
    echo "### Graphyne $version ($arch) on a clean Mac (macOS $(sw_vers -productVersion), $(uname -m))"
    echo
    echo "| Step | Result | Note |"
    echo "|---|---|---|"
    printf '%s\n' "${results[@]}"
} > "$out/summary.md"
[[ -n "${GITHUB_STEP_SUMMARY:-}" ]] && cat "$out/summary.md" >> "$GITHUB_STEP_SUMMARY"
exit $((failed > 0))
