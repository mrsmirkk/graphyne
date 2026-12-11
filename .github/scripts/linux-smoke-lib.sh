# Helpers of the Linux release checks (linux-release-smoke.sh, linux-packages-smoke.sh), sourced:
# results, the window under the virtual X screen, keys, and the update card's button. They use
# the caller's $out (results folder), $work (scratch folder) and $bin (the program started).
results=()
failed=0
report() { # step ok note
    local mark="✅"; [[ "$2" == 1 ]] || { mark="❌"; failed=$((failed + 1)); }
    results+=("| $1 | $mark | $3 |")
    echo "$([[ "$2" == 1 ]] && echo PASS || echo FAIL) $1 $3"
}
ok() { "$@" >/dev/null 2>&1 && echo 1 || echo 0; }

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

# The results as a Markdown table (summary.md, and the job's summary on GitHub).
summary() { # title
    {
        echo "### $1"
        echo
        echo "| Step | Result | Note |"
        echo "|---|---|---|"
        printf '%s\n' "${results[@]}"
    } > "$out/summary.md"
    [[ -n "${GITHUB_STEP_SUMMARY:-}" ]] && cat "$out/summary.md" >> "$GITHUB_STEP_SUMMARY"
}
