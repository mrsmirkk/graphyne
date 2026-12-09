#!/usr/bin/env bash
# The Linux package on a clean machine, the way a new user meets it: the tar.gz from a release
# (checked against the SHA-256 GitHub lists and the .sha256 file) or a freshly built one, unpacked
# and started with nothing set up (data in ~/.local/share/graphyne). Then the main paths with a
# screenshot each: Welcome, a project, Go to File, Run, the terminal, Settings, Plugins, quitting
# and the session coming back. Runs under a virtual X screen with a window manager (openbox), so
# focus and Alt+F4 work as on a desktop. Results go to <out-dir>; the run fails when Graphyne exits
# early or a step's check doesn't hold.
#   xvfb-run -a -s "-screen 0 1600x1000x24" linux-release-smoke.sh --tag v0.1.0-alpha.23 <out-dir>
#   xvfb-run -a -s "-screen 0 1600x1000x24" linux-release-smoke.sh --package dist/Graphyne-…-linux-x64.tar.gz <out-dir>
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
ok() { "$@" >/dev/null 2>&1 && echo 1 || echo 0; }

# ---------------------------------------------------------------- the package
if [[ "$mode" == "--tag" ]]; then
    tag="$source"
    [[ -n "$tag" ]] || tag="$(gh api "repos/$repo/releases?per_page=1" --jq '.[0].tag_name')"
    version="${tag#v}"
    name="Graphyne-$version-linux-x64.tar.gz"
    gh release download "$tag" -R "$repo" -p "$name" -p "$name.sha256" -D "$work" || { report "Download $name" 0 "not in release $tag"; exit 1; }
    pkg="$work/$name"
    listed="$(gh api "repos/$repo/releases/tags/$tag" --jq ".assets[] | select(.name == \"$name\") | .digest" | sed 's/^sha256://')"
else
    pkg="$(realpath "$source")"
    name="$(basename "$pkg")"
    version="$(echo "$name" | sed -E 's/^Graphyne-(.*)-linux-x64\.tar\.gz$/\1/')"
    listed=""
fi
hash="$(sha256sum "$pkg" | cut -d' ' -f1)"
file="$(cut -d' ' -f1 < "$pkg.sha256" 2>/dev/null)"
size="$(du -m "$pkg" | cut -f1)"
if [[ -n "$listed" ]]; then
    report "Download $name (${size} MB)" "$([[ "$hash" == "$listed" && "$hash" == "$file" ]] && echo 1 || echo 0)" "SHA-256 $hash; GitHub lists $listed, .sha256 has $file"
else
    report "Package $name (${size} MB)" "$([[ "$hash" == "$file" ]] && echo 1 || echo 0)" "SHA-256 $hash; .sha256 has $file"
fi

# Unpacked where a user would keep it.
apps="$HOME/Applications"
mkdir -p "$apps"
tar -xzf "$pkg" -C "$apps"
dir="$apps/${name%.tar.gz}"
bin="$dir/graphyne"
report "Unpack" "$([[ -x "$bin" ]] && echo 1 || echo 0)" "~/Applications/${name%.tar.gz}: $(cd "$dir" 2>/dev/null && ls | tr '\n' ' ')"
[[ -x "$bin" ]] || exit 1
(cd "$dir" && find . -type f | sort) > "$out/package.txt"
report "Licences in the package" "$(ok grep -q "JetBrains Mono 2.304 and Inter 4.1" "$dir/THIRD-PARTY-NOTICES.md")" "THIRD-PARTY-NOTICES.md lists the fonts"

# Libraries: everything the program links is on a stock system, and glibc 2.35 is enough.
ldd "$bin" > "$out/ldd.txt" 2>&1
missing="$(grep "not found" "$out/ldd.txt" | tr -s ' \t' ' ' | tr '\n' ';')"
report "Libraries found (ldd)" "$([[ -z "$missing" ]] && echo 1 || echo 0)" "${missing:-$(grep -c '=>' "$out/ldd.txt") libraries}"
glibc="$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)"
report "Needs glibc 2.35 or older" "$(printf '%s\n%s\n' "${glibc#GLIBC_}" 2.35 | sort -V | head -n 1 | grep -qx "${glibc#GLIBC_}" && echo 1 || echo 0)" "newest symbol $glibc"

# The application menu entry (install-desktop-entry.sh), then gone again with --remove.
entry="$HOME/.local/share/applications/graphyne.desktop"
"$dir/install-desktop-entry.sh" > /dev/null
exec_line="$(grep '^Exec=' "$entry" 2>/dev/null)"
valid="$(desktop-file-validate "$entry" 2>&1 | grep -E "error|warning")"
report "Menu entry (install-desktop-entry.sh)" "$([[ "$exec_line" == "Exec=\"$bin\" %F" && -z "$valid" && -f "$HOME/.local/share/icons/hicolor/256x256/apps/graphyne.png" ]] && echo 1 || echo 0)" "${exec_line/$HOME/~}${valid:+; $valid}"
"$dir/install-desktop-entry.sh" --remove > /dev/null
report "Menu entry removed (--remove)" "$([[ ! -e "$entry" ]] && echo 1 || echo 0)" ""

# ---------------------------------------------------------------- driving the window
openbox > "$out/openbox.log" 2>&1 &
wm=$!
sleep 2
export RUST_LOG=info GRAPHYNE_STARTUP_TRACE=1
unset GRAPHYNE_STATE_DIR GRAPHYNE_CONFIG_DIR GRAPHYNE_PLUGINS_DIR

shot() { import -window root "$out/$1.png" 2>/dev/null; }
# One Graphyne runs at a time: its window by process id, else by its class.
win() { { xdotool search --onlyvisible --pid "$1" 2>/dev/null || xdotool search --onlyvisible --class graphyne 2>/dev/null; } | head -n 1; }
title() { local w; w="$(win "$1")"; [[ -n "$w" ]] && xdotool getwindowname "$w"; }
front() { local w; w="$(win "$1")"; [[ -n "$w" ]] && xdotool windowactivate --sync "$w" 2>/dev/null; sleep 0.5; }
keys() { xdotool key --clearmodifiers "$1"; sleep "${2:-1.5}"; }
type_text() { xdotool type --delay 40 "$1"; sleep "${2:-1}"; }
alive() { kill -0 "$1" 2>/dev/null || { report "$2" 0 "graphyne exited (see $3.log)"; return 1; }; }
start() { # log args…
    local log="$1"; shift
    "$bin" "$@" > "$out/$log.log" 2>&1 &
    pid=$!
    for _ in $(seq 40); do [[ -n "$(win $pid)" ]] && break; kill -0 $pid 2>/dev/null || break; sleep 1; done
    sleep 4
    front $pid
}

# A project: Python and Rust files, a git repository.
demo="$work/demo"
mkdir -p "$demo/src"
printf "# Graphyne release check\nname = 'Linux'\nfor i in range(3):\n    print(f'Hello from {name} #{i}')\n" > "$demo/hello.py"
printf 'fn main() {\n    println!("Hello from Rust");\n}\n' > "$demo/src/main.rs"
printf '# Demo\n\nA project for the release check.\n' > "$demo/README.md"
git -C "$demo" init -q && git -C "$demo" add . && git -C "$demo" -c user.name=ci -c user.email=ci@example.invalid commit -qm init

# 1. First start: Welcome.
start welcome
if alive $pid "First start (Welcome)" welcome; then
    shot 01-welcome
    t="$(title $pid)"
    report "First start (Welcome)" "$([[ "$t" == *Welcome* ]] && echo 1 || echo 0)" "window: $t"
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
sleep 1

# 2. A project window, Go to File, Run, the terminal, Settings, Plugins.
start project "$demo"
if alive $pid "Project window" project; then
    shot 02-project
    t="$(title $pid)"
    first="$(grep -h "first frame drawn" "$out/project.log" | head -n 1 | tr -s ' ')"
    report "Project window" "$([[ "$t" == *demo* ]] && echo 1 || echo 0)" "window: $t; ${first:-no first-frame line}"
    # The title as the window manager shows it (UTF-8, from _NET_WM_NAME).
    net_name="$(LC_ALL=C.UTF-8 xprop -id "$(win $pid)" _NET_WM_NAME 2>/dev/null | sed -n 's/^_NET_WM_NAME([^)]*) = "\(.*\)"$/\1/p')"
    report "Title for the window manager (_NET_WM_NAME)" "$([[ "$net_name" == "demo — Graphyne" ]] && echo 1 || echo 0)" "${net_name:-not set}"

    keys ctrl+k 1; type_text hello.py; keys Return 2.5
    shot 03-editor
    alive $pid "Go to File" project && report "Go to File (Ctrl+K) opens hello.py" 1 "see 03-editor.png"

    keys shift+F10 8
    shot 04-run
    alive $pid "Run" project && report "Run hello.py (Shift+F10)" 1 "see 04-run.png"
    # The .venv Graphyne made has the Python a terminal runs: python3 on PATH.
    for _ in $(seq 90); do [[ -f "$demo/.venv/pyvenv.cfg" ]] && break; sleep 1; done
    venv="$(sed -n 's/^version[^=]*= *//p' "$demo/.venv/pyvenv.cfg" 2>/dev/null | head -n 1)"
    path_py="$(python3 --version 2>&1 | cut -d' ' -f2)"
    report ".venv made from python3 on PATH" "$([[ -n "$venv" && "$venv" == "$path_py" ]] && echo 1 || echo 0)" ".venv ${venv:-none}, python3 on PATH $path_py"

    keys ctrl+j 1.5; keys ctrl+j 3
    type_text "echo graphyne-terminal-ok"; keys Return 2.5
    shot 05-terminal
    alive $pid "Terminal" project && report "Terminal (Ctrl+J)" 1 "see 05-terminal.png"

    keys ctrl+comma 2.5
    shot 06-settings
    alive $pid "Settings" project && report "Settings (Ctrl+,)" 1 "see 06-settings.png"

    keys Escape 0.5
    keys ctrl+shift+o 1.5; type_text Plugins; keys Return 2.5
    shot 07-plugins
    alive $pid "Plugins" project && report "Plugins page" 1 "see 07-plugins.png"

    # Closing the window (in the editor Ctrl+Q is documentation): the session is saved.
    keys Escape 0.5
    front $pid
    keys alt+F4 4
    if kill -0 $pid 2>/dev/null; then
        report "Quit (Alt+F4)" 0 "still running"
        kill $pid; wait $pid 2>/dev/null
    else
        wait $pid; code=$?
        report "Quit (Alt+F4)" "$([[ $code == 0 ]] && echo 1 || echo 0)" "exit code $code"
    fi
fi
sleep 1

# The project's layout and the session are kept in ~/.local/share/graphyne.
data="$HOME/.local/share/graphyne"
kept="$(cd "$data" 2>/dev/null && find . -type f | sed 's|^\./||' | sort | head -n 12 | tr '\n' ' ')"
report "Data folder" "$([[ -f "$data/session.json" ]] && echo 1 || echo 0)" "~/.local/share/graphyne: $kept"
# Go to File really opened hello.py: the project's saved layout has it as a tab.
report "hello.py open when the project closed" "$(grep -qsE '[/"]hello\.py"' "$data"/projects/demo-*.json && echo 1 || echo 0)" "tabs: $(grep -hoE '"path": *"[^"]*"' "$data"/projects/demo-*.json 2>/dev/null | sed 's|.*/||; s|"||g' | tr '\n' ' ')"

# 3. A start without arguments reopens the project.
start reopen
if alive $pid "Session restored" reopen; then
    shot 08-reopened
    t="$(title $pid)"
    report "Session restored" "$([[ "$t" == *demo* ]] && echo 1 || echo 0)" "window: $t"
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null

# 4. Updating itself, as a user does it: a newer release (this package again as 9.9.9, with a
# marker file, in a local release list) brings up the card; Update, then Restart now. The new
# copy reopens the project; a plugin the user put next to graphyne stays.
newname="Graphyne-9.9.9-linux-x64"
mkdir -p "$work/new"
tar -xzf "$pkg" -C "$work/new" && mv "$work/new/${name%.tar.gz}" "$work/new/$newname"
echo 9.9.9 > "$work/new/$newname/UPDATE-MARKER"
tar -czf "$work/$newname.tar.gz" -C "$work/new" "$newname"
newsha="$(sha256sum "$work/$newname.tar.gz" | cut -d' ' -f1)"
cat > "$work/releases.json" <<JSON
[{"tag_name":"v9.9.9","draft":false,"html_url":"file://$work","assets":[
  {"name":"$newname.tar.gz","browser_download_url":"file://$work/$newname.tar.gz","size":$(stat -c%s "$work/$newname.tar.gz"),"digest":"sha256:$newsha"}]}]
JSON
mkdir -p "$dir/plugins/my-own"
echo '{ "id": "my-own", "name": "My own", "version": "0.1.0" }' > "$dir/plugins/my-own/plugin.json"

# The card's primary button (Update, then Restart now): the widest rows of the accent colour in
# the window's bottom-right corner, where the card is. Prints "x y" on the screen.
button() {
    local w x y wd ht
    w="$(win "$1")"; [[ -n "$w" ]] || return 1
    eval "$(xdotool getwindowgeometry --shell "$w" | sed -E 's/^(X|Y|WIDTH|HEIGHT)=/G\1=/' | grep '^G')"
    import -window root "$work/card.png" 2>/dev/null
    python3 - "$work/card.png" $((GX + GWIDTH - 470)) $((GY + GHEIGHT - 320)) $((GX + GWIDTH)) $((GY + GHEIGHT - 20)) <<'PY'
import subprocess, sys
png, x0, y0, x1, y1 = sys.argv[1], *map(int, sys.argv[2:])
txt = subprocess.run(["convert", png, "-crop", f"{x1 - x0}x{y1 - y0}+{x0}+{y0}", "+repage", "-depth", "8", "txt:-"], capture_output=True, text=True).stdout
rows = {}
for line in txt.splitlines()[1:]:
    if "#3F86F6" in line.upper():
        x, y = map(int, line.split(":")[0].split(","))
        rows.setdefault(y, []).append(x)
wide = {y: xs for y, xs in rows.items() if len(xs) >= 40}
if not wide:
    sys.exit(1)
xs = [x for v in wide.values() for x in v]
print(x0 + (min(xs) + max(xs)) // 2, y0 + (min(wide) + max(wide)) // 2)
PY
}
click_button() { # pid what wait-seconds
    local at
    for _ in $(seq "$3"); do
        at="$(button "$1")" && break
        sleep 1
    done
    [[ -n "$at" ]] || { report "$2" 0 "no card button found"; return 1; }
    front "$1"
    # Then away: a button under the pointer has its hover colour.
    xdotool mousemove ${at% *} ${at#* } sleep 0.3 click 1 sleep 0.3 mousemove 5 5
    report "$2" 1 "clicked at $at"
}

export GRAPHYNE_UPDATE_URL="file://$work/releases.json" GRAPHYNE_UPDATE_CURRENT=9.9.8
start update
if alive $pid "Update offered" update; then
    # The first check runs 20 s after the start.
    if click_button $pid "Update offered, Update clicked" 60; then
        shot 09-update-card
        for _ in $(seq 60); do [[ -f "$dir/UPDATE-MARKER" ]] && break; sleep 1; done
        report "Package checked and put in place" "$([[ -f "$dir/UPDATE-MARKER" ]] && echo 1 || echo 0)" "UPDATE-MARKER $([[ -f "$dir/UPDATE-MARKER" ]] && echo present || echo missing) in ~/Applications/${name%.tar.gz}"
        sleep 2
        shot 10-update-ready
        old=$pid
        if click_button $old "Restart now clicked" 20; then
            for _ in $(seq 20); do kill -0 $old 2>/dev/null || break; sleep 1; done
            wait $old 2>/dev/null; code=$?
            pid=""
            for _ in $(seq 30); do pid="$(pgrep -n -f "$bin --reopen-session")" && break; sleep 1; done
            for _ in $(seq 30); do [[ -n "$pid" && -n "$(win "$pid")" ]] && break; sleep 1; done
            sleep 4
            t="$( [[ -n "$pid" ]] && title "$pid")"
            report "Restarted into the new copy" "$([[ -n "$pid" && "$t" == *demo* ]] && ! kill -0 $old 2>/dev/null && echo 1 || echo 0)" "old copy exited (code $code); new: ${pid:-none}, window: ${t:-none}"
            shot 11-update-restarted
            left="$(find "$dir" -name '*.old-update' | tr '\n' ' ')"
            report "After the update: user plugin kept, nothing left over" "$([[ -f "$dir/plugins/my-own/plugin.json" && -x "$bin" && -z "$left" ]] && echo 1 || echo 0)" "plugins: $(ls "$dir/plugins" | tr '\n' ' ')${left:+; left: $left}"
            [[ -n "$pid" ]] && { kill $pid 2>/dev/null; for _ in $(seq 10); do kill -0 $pid 2>/dev/null || break; sleep 1; done; }
        fi
    fi
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
unset GRAPHYNE_UPDATE_URL GRAPHYNE_UPDATE_CURRENT
kill $wm 2>/dev/null

# The fonts that ship inside Graphyne are the ones used.
fonts="$(grep -h "fonts: interface" "$out/welcome.log" | head -n 1)"
report "Bundled fonts used (Inter, JetBrains Mono)" "$([[ "$fonts" == *"interface Inter, code JetBrains Mono"* ]] && echo 1 || echo 0)" "${fonts:-no fonts line}"

# Errors and panics in the logs. Xvfb's virtual mouse has no scroll wheel, which gpui logs as
# "Found no xinput mouse pointers" (a real mouse or touchpad has one): not counted.
grep -HE "panicked|\bERROR\b" "$out"/welcome.log "$out"/project.log "$out"/reopen.log "$out"/update.log | grep -v "Found no xinput mouse pointers" > "$out/log-errors.txt"
report "No panics or errors in the logs" "$([[ ! -s "$out/log-errors.txt" ]] && echo 1 || echo 0)" "$(wc -l < "$out/log-errors.txt") lines"

{
    echo "### Graphyne $version on a clean Linux runner ($(. /etc/os-release && echo "$PRETTY_NAME"))"
    echo
    echo "| Step | Result | Note |"
    echo "|---|---|---|"
    printf '%s\n' "${results[@]}"
} > "$out/summary.md"
[[ -n "${GITHUB_STEP_SUMMARY:-}" ]] && cat "$out/summary.md" >> "$GITHUB_STEP_SUMMARY"
exit $((failed > 0))
