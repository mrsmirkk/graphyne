#!/usr/bin/env bash
# Starts the Linux build on a virtual X screen (run it under xvfb-run, with Mesa's software
# Vulkan installed) and takes screenshots: the welcome window, a project window and a file
# opened with Ctrl+K. Everything Graphyne writes stays in a temporary folder.
# Usage:  xvfb-run -a -s "-screen 0 1600x1000x24" .github/scripts/linux-smoke.sh <binary> <out-dir>
set -uo pipefail
bin="$(realpath "$1")"
out="$(realpath -m "$2")"
mkdir -p "$out"
work="$(mktemp -d)"
export GRAPHYNE_STATE_DIR="$work/state" GRAPHYNE_CONFIG_DIR="$work/config" GRAPHYNE_PLUGINS_DIR="$work/plugins"
mkdir -p "$GRAPHYNE_STATE_DIR" "$GRAPHYNE_CONFIG_DIR" "$GRAPHYNE_PLUGINS_DIR"
echo '{ "updates.check": false, "python.auto_environment": false }' > "$GRAPHYNE_STATE_DIR/settings.json"
export RUST_LOG=info

demo="$work/demo"
mkdir -p "$demo/src"
cat > "$demo/src/main.rs" <<'EOF'
// Graphyne on Linux.
fn main() {
    let greeting = "Hello from Linux";
    for i in 0..3 {
        println!("{greeting} #{i}");
    }
}
EOF
printf '# Demo\n\nA project for the Linux smoke test.\n' > "$demo/README.md"
git -C "$demo" init -q && git -C "$demo" add . && git -C "$demo" -c user.name=ci -c user.email=ci@example.invalid commit -qm init

# A bare X server sends no visibility events until something happens, so GPUI hasn't drawn yet:
# moving the pointer is that something (a desktop's window manager does it on its own).
shot() { xdotool mousemove 5 5 mousemove 800 500; sleep 2; import -window root "$out/$1.png" && echo "shot $1"; }
alive() { kill -0 "$1" 2>/dev/null || { echo "graphyne exited early (see $2.log)"; return 1; }; }

"$bin" > "$out/welcome.log" 2>&1 &
pid=$!
sleep 15
alive $pid welcome && shot welcome
kill $pid 2>/dev/null; wait $pid 2>/dev/null

"$bin" "$demo" > "$out/project.log" 2>&1 &
pid=$!
sleep 20
if alive $pid project; then
    shot project
    win="$(xdotool search --name 'demo' | head -n 1)"
    [[ -n "$win" ]] && xdotool windowfocus --sync "$win"
    xdotool key ctrl+k; sleep 1
    xdotool type --delay 50 main.rs; sleep 1
    xdotool key Return; sleep 4
    shot editor
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
# The fonts that ship inside Graphyne are the ones used.
grep -h "fonts: interface Inter, code JetBrains Mono" "$out/welcome.log" || { echo "bundled fonts not used:"; grep -h "fonts:" "$out"/*.log; exit 1; }
ls "$out"/*.png >/dev/null 2>&1
