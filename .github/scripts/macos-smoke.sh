#!/usr/bin/env bash
# Starts the macOS build in the runner's desktop session and takes screenshots: the welcome
# window, a project window and a file opened with Cmd+K. Everything Graphyne writes stays in
# a temporary folder. Usage:  .github/scripts/macos-smoke.sh <binary> <out-dir>
set -uo pipefail
bin="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
mkdir -p "$2"
out="$(cd "$2" && pwd)"
work="$(mktemp -d)"
export GRAPHYNE_STATE_DIR="$work/state" GRAPHYNE_CONFIG_DIR="$work/config" GRAPHYNE_PLUGINS_DIR="$work/plugins"
mkdir -p "$GRAPHYNE_STATE_DIR" "$GRAPHYNE_CONFIG_DIR" "$GRAPHYNE_PLUGINS_DIR"
echo '{ "updates.check": false, "python.auto_environment": false }' > "$GRAPHYNE_STATE_DIR/settings.json"
export RUST_LOG=info GRAPHYNE_STARTUP_TRACE=1

demo="$work/demo"
mkdir -p "$demo/src"
cat > "$demo/src/main.rs" <<'EOF'
// Graphyne on macOS.
fn main() {
    let greeting = "Hello from macOS";
    for i in 0..3 {
        println!("{greeting} #{i}");
    }
}
EOF
printf '# Demo\n\nA project for the macOS smoke test.\n' > "$demo/README.md"
git -C "$demo" init -q && git -C "$demo" add . && git -C "$demo" -c user.name=ci -c user.email=ci@example.invalid commit -qm init

shot() { screencapture -x "$out/$1.png" && echo "shot $1"; }
alive() { kill -0 "$1" 2>/dev/null || { echo "graphyne exited early (see $2.log)"; return 1; }; }
# Brings the process's window to the front (System Events, which the runner allows).
front() {
    osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $1) to true" 2>&1
    echo "frontmost: $(osascript -e 'tell application "System Events" to get name of first process whose frontmost is true' 2>&1)"
}

status=0
"$bin" > "$out/welcome.log" 2>&1 &
pid=$!
sleep 15
if alive $pid welcome; then front $pid; sleep 2; shot welcome; else status=1; fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null

"$bin" "$demo" > "$out/project.log" 2>&1 &
pid=$!
sleep 20
if alive $pid project; then
    front $pid; sleep 2
    shot project
    osascript -e 'tell application "System Events" to keystroke "k" using command down'; sleep 1
    osascript -e 'tell application "System Events" to keystroke "main.rs"'; sleep 1
    osascript -e 'tell application "System Events" to key code 36'; sleep 4
    shot editor
else
    status=1
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
grep -h "first frame drawn" "$out"/*.log || { echo "no 'first frame drawn' in the logs"; status=1; }
grep -h "fonts: interface Inter, code JetBrains Mono" "$out/welcome.log" || { echo "bundled fonts not used:"; grep -h "fonts:" "$out"/*.log; status=1; }
ls "$out"/*.png >/dev/null 2>&1 || status=1
exit $status
