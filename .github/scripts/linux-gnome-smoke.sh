#!/usr/bin/env bash
# Starts the Linux build under GNOME Shell on Wayland, headless (GNOME leaves the window frame
# to the application, so Graphyne draws its own caption buttons and resize edges there) and
# takes a screenshot through GNOME's own screenshot service. Everything Graphyne writes stays
# in a temporary folder.
# Usage:  dbus-run-session -- .github/scripts/linux-gnome-smoke.sh <binary> <out-dir>
set -uo pipefail
bin="$(realpath "$1")"
out="$(realpath -m "$2")"
mkdir -p "$out"
work="$(mktemp -d)"
export XDG_RUNTIME_DIR="$work/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
export GRAPHYNE_STATE_DIR="$work/state" GRAPHYNE_CONFIG_DIR="$work/config" GRAPHYNE_PLUGINS_DIR="$work/plugins"
mkdir -p "$GRAPHYNE_STATE_DIR" "$GRAPHYNE_CONFIG_DIR" "$GRAPHYNE_PLUGINS_DIR"
echo '{ "updates.check": false, "python.auto_environment": false }' > "$GRAPHYNE_STATE_DIR/settings.json"
export RUST_LOG=info

demo="$work/demo"
mkdir -p "$demo"
printf '# Demo\n\nGraphyne under GNOME on Wayland.\n' > "$demo/README.md"

gnome-shell --headless --wayland --no-x11 --virtual-monitor 1600x1000 --unsafe-mode > "$out/gnome-shell.log" 2>&1 &
shell=$!
for _ in $(seq 30); do
    [[ -S "$XDG_RUNTIME_DIR/wayland-0" ]] && break
    sleep 1
done
if [[ ! -S "$XDG_RUNTIME_DIR/wayland-0" ]]; then
    echo "GNOME Shell did not start (see gnome-shell.log)"
    kill $shell 2>/dev/null
    exit 1
fi
sleep 5
export WAYLAND_DISPLAY=wayland-0
unset DISPLAY

shot() {
    gdbus call --session --dest org.gnome.Shell.Screenshot --object-path /org/gnome/Shell/Screenshot \
        --method org.gnome.Shell.Screenshot.Screenshot false false "$out/$1.png" && echo "shot $1"
}

"$bin" "$demo" > "$out/gnome-project.log" 2>&1 &
pid=$!
sleep 20
if kill -0 $pid 2>/dev/null; then
    shot gnome-project
else
    echo "graphyne exited early (see gnome-project.log)"
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
kill $shell 2>/dev/null; wait $shell 2>/dev/null
ls "$out"/gnome-*.png >/dev/null 2>&1
