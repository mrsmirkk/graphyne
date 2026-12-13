#!/usr/bin/env bash
# The Linux .deb and AppImage on a clean machine, the way a user meets them:
# - deb: installed with apt (which brings the libraries it needs), started as `graphyne`, its
#   menu entry; updated through the card (Restart now installs the newer .deb as root; sudo
#   without a password stands in for the password dialog), then removed with apt;
# - appimage: kept in ~/Applications and run as it is; updated through the card (the AppImage
#   is replaced by the newer one).
# Both: a project opens, the bundled extensions are in ~/.config/graphyne/plugins (the program's
# own folder is read-only), a plugin the user added survives the update. Runs under a virtual X
# screen with a window manager. The AppImage's update builds a newer AppImage: $APPIMAGETOOL and
# $APPIMAGE_RUNTIME (get-appimagetool.sh).
#   xvfb-run -a -s "-screen 0 1600x1000x24" linux-packages-smoke.sh deb dist/Graphyne-…-linux-x64.deb <out-dir>
#   xvfb-run -a -s "-screen 0 1600x1000x24" linux-packages-smoke.sh appimage dist/Graphyne-…-linux-x64.AppImage <out-dir>
set -uo pipefail
kind="$1"
pkg="$(realpath "$2")"
mkdir -p "$3"
out="$(cd "$3" && pwd)"
work="$(mktemp -d)"
source "$(dirname "$0")/linux-smoke-lib.sh"

name="$(basename "$pkg")"
version="$(echo "$name" | sed -E 's/^Graphyne-(.*)-linux-x64\.(deb|AppImage)$/\1/')"
hash="$(sha256sum "$pkg" | cut -d' ' -f1)"
file="$(cut -d' ' -f1 < "$pkg.sha256" 2>/dev/null)"
report "Package $name ($(du -m "$pkg" | cut -f1) MB)" "$([[ "$hash" == "$file" ]] && echo 1 || echo 0)" "SHA-256 $hash; .sha256 has $file"

config="$HOME/.config/graphyne"
data="$HOME/.local/share/graphyne"

# ---------------------------------------------------------------- installing
if [[ "$kind" == deb ]]; then
    sudo apt-get install -y "$pkg" > "$out/apt-install.log" 2>&1
    code=$?
    installed="$(dpkg-query -W -f '${Version}' graphyne 2>/dev/null)"
    report "Install with apt" "$([[ $code == 0 && "$installed" == "${version/-/\~}" ]] && echo 1 || echo 0)" "exit code $code; graphyne $installed; $(grep -c '^Setting up' "$out/apt-install.log") packages set up"
    bin=/usr/bin/graphyne
    report "graphyne on PATH" "$([[ "$(command -v graphyne)" == "$bin" && -x /opt/graphyne/graphyne ]] && echo 1 || echo 0)" "$(command -v graphyne) -> $(readlink -f "$bin")"
    ldd /opt/graphyne/graphyne > "$out/ldd.txt" 2>&1
    missing="$(grep "not found" "$out/ldd.txt" | tr -s ' \t' ' ' | tr '\n' ';')"
    report "Libraries found (ldd)" "$([[ -z "$missing" ]] && echo 1 || echo 0)" "${missing:-$(grep -c '=>' "$out/ldd.txt") libraries}"
    entry=/usr/share/applications/graphyne.desktop
    valid="$(desktop-file-validate "$entry" 2>&1 | grep -E "error|warning")"
    report "Menu entry and icon" "$([[ -f "$entry" && -z "$valid" && -f /usr/share/icons/hicolor/256x256/apps/graphyne.png ]] && echo 1 || echo 0)" "$(grep '^Exec=' "$entry" 2>/dev/null)${valid:+; $valid}"
else
    apps="$HOME/Applications"
    mkdir -p "$apps"
    cp "$pkg" "$apps/$name"
    chmod +x "$apps/$name"
    bin="$apps/$name"
    report "Kept in ~/Applications, executable" "$([[ -x "$bin" ]] && echo 1 || echo 0)" "~/Applications/$name"
fi

# ---------------------------------------------------------------- a project
openbox > "$out/openbox.log" 2>&1 &
wm=$!
sleep 2
export RUST_LOG=info
unset GRAPHYNE_STATE_DIR GRAPHYNE_CONFIG_DIR GRAPHYNE_PLUGINS_DIR

demo="$work/demo"
mkdir -p "$demo"
printf "print('Hello from the %s')\n" "$kind" > "$demo/hello.py"
printf '# Demo\n' > "$demo/README.md"

start project "$demo"
if alive $pid "Project window" project; then
    shot 01-project
    t="$(title $pid)"
    report "Project window" "$([[ "$t" == *demo* ]] && echo 1 || echo 0)" "window: $t"
    bundled="$(ls "$config/plugins" 2>/dev/null | tr '\n' ' ')"
    report "Bundled extensions in ~/.config/graphyne/plugins" "$([[ -f "$config/plugins/nord-theme/plugin.json" ]] && echo 1 || echo 0)" "the program's folder is read-only; plugins: ${bundled:-none}"
    front $pid
    keys alt+F4 4
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
sleep 1
mkdir -p "$config/plugins/my-own"
echo '{ "id": "my-own", "name": "My own", "version": "0.1.0" }' > "$config/plugins/my-own/plugin.json"

# ---------------------------------------------------------------- updating
# This package again as 9.9.9, with a marker file, in a local release list.
newname="Graphyne-9.9.9-linux-x64"
if [[ "$kind" == deb ]]; then
    dpkg-deb -R "$pkg" "$work/deb-9.9.9"
    sed -i 's/^Version: .*/Version: 9.9.9/' "$work/deb-9.9.9/DEBIAN/control"
    echo 9.9.9 > "$work/deb-9.9.9/opt/graphyne/UPDATE-MARKER"
    new="$work/$newname.deb"
    dpkg-deb --root-owner-group --build "$work/deb-9.9.9" "$new" > /dev/null
    export GRAPHYNE_UPDATE_ELEVATE="sudo -n"
else
    # The copy made executable above (a downloaded artifact loses the executable bit).
    (cd "$work" && "$bin" --appimage-extract > /dev/null)
    echo 9.9.9 > "$work/squashfs-root/usr/bin/UPDATE-MARKER"
    new="$work/$newname.AppImage"
    ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream --runtime-file "$APPIMAGE_RUNTIME" "$work/squashfs-root" "$new" > "$out/appimagetool.log" 2>&1
fi
report "Package of 9.9.9 built" "$([[ -s "$new" ]] && echo 1 || echo 0)" "$(basename "$new")"
newsha="$(sha256sum "$new" | cut -d' ' -f1)"
cat > "$work/releases.json" <<JSON
[{"tag_name":"v9.9.9","draft":false,"html_url":"file://$work","assets":[
  {"name":"$(basename "$new")","browser_download_url":"file://$new","size":$(stat -c%s "$new"),"digest":"sha256:$newsha"}]}]
JSON

export GRAPHYNE_UPDATE_URL="file://$work/releases.json" GRAPHYNE_UPDATE_CURRENT=9.9.8

# .deb: first an install that is refused (`false` stands in for the password prompt). The old
# version comes back, keeps the package and says on its card how to install it by hand.
if [[ "$kind" == deb ]]; then
    export GRAPHYNE_UPDATE_ELEVATE=false
    start refused
    if alive $pid "Refused install: update offered" refused && click_button $pid "Refused install: Update clicked" 60; then
        for _ in $(seq 60); do [[ -f "$data/update/$newname.deb" ]] && break; sleep 1; done
        sleep 2
        old=$pid
        if click_button $old "Refused install: Restart now clicked" 20; then
            for _ in $(seq 20); do kill -0 $old 2>/dev/null || break; sleep 1; done
            wait $old 2>/dev/null
            pid=""
            for _ in $(seq 60); do pid="$(pgrep -n -f -- "--reopen-session")" && [[ "$pid" != "$old" ]] && break; pid=""; sleep 1; done
            for _ in $(seq 60); do [[ -n "$pid" && -n "$(win "$pid")" ]] && break; sleep 1; done
            sleep 4
            shot 02-update-refused
            now="$(dpkg-query -W -f '${Version}' graphyne 2>/dev/null)"
            cp "$data/update.log.old" "$out/update-refused.log" 2>/dev/null
            report "Refused install: old version back, package kept" "$([[ -n "$pid" && "$now" == "${version/-/\~}" && -f "$data/$newname.deb" ]] && echo 1 || echo 0)" "dpkg: graphyne $now; running: ${pid:-none}; kept: $(ls "$data"/*.deb 2>/dev/null | sed "s|$HOME|~|" | tr '\n' ' ')"
            # The card is up, its primary button "Copy command".
            report "Refused install: the card says so" "$([[ -n "$pid" ]] && button "$pid" > /dev/null && echo 1 || echo 0)" "see 02-update-refused.png"
        fi
    fi
    kill $pid 2>/dev/null; wait $pid 2>/dev/null
    sleep 1
    export GRAPHYNE_UPDATE_ELEVATE="sudo -n"
fi

start update
if alive $pid "Update offered" update; then
    # The first check runs 20 s after the start.
    if click_button $pid "Update offered, Update clicked" 60; then
        shot 02-update-card
        if [[ "$kind" == deb ]]; then
            downloaded="$data/update/$newname.deb"
            for _ in $(seq 60); do [[ -f "$downloaded" ]] && break; sleep 1; done
            report "Package downloaded and checked" "$([[ -f "$downloaded" && ! -f /opt/graphyne/UPDATE-MARKER ]] && echo 1 || echo 0)" "$([[ -f "$downloaded" ]] && echo "update/$newname.deb" || echo "not downloaded"); nothing installed before Restart now"
        else
            for _ in $(seq 60); do [[ "$(sha256sum "$bin" | cut -d' ' -f1)" == "$newsha" ]] && break; sleep 1; done
            report "AppImage replaced by the new one" "$([[ "$(sha256sum "$bin" | cut -d' ' -f1)" == "$newsha" && -x "$bin" ]] && echo 1 || echo 0)" "~/Applications/$name (same name, executable)"
        fi
        sleep 2
        shot 03-update-ready
        old=$pid
        if click_button $old "Restart now clicked" 20; then
            for _ in $(seq 20); do kill -0 $old 2>/dev/null || break; sleep 1; done
            wait $old 2>/dev/null; code=$?
            pid=""
            # The new copy is started with --reopen-session (for the .deb by the shell that installs
            # it first, which becomes graphyne).
            for _ in $(seq 60); do pid="$(pgrep -n -f -- "--reopen-session")" && [[ "$pid" != "$old" ]] && break; pid=""; sleep 1; done
            for _ in $(seq 120); do [[ -n "$pid" && -n "$(win "$pid")" ]] && break; sleep 1; done
            sleep 4
            t="$( [[ -n "$pid" ]] && title "$pid")"
            report "Restarted into the new version" "$([[ -n "$pid" && "$t" == *demo* ]] && ! kill -0 $old 2>/dev/null && echo 1 || echo 0)" "old copy exited (code $code); new: ${pid:-none}, window: ${t:-none}"
            shot 04-update-restarted
            if [[ "$kind" == deb ]]; then
                cp "$data/update.log" "$out/" 2>/dev/null
                now="$(dpkg-query -W -f '${Version}' graphyne 2>/dev/null)"
                report "Installed version now 9.9.9" "$([[ "$now" == 9.9.9 && -f /opt/graphyne/UPDATE-MARKER ]] && echo 1 || echo 0)" "dpkg: graphyne $now; UPDATE-MARKER $([[ -f /opt/graphyne/UPDATE-MARKER ]] && echo present || echo missing)"
            else
                # The AppImage's runtime (the file itself) stays to serve the mount; the program
                # runs from the mount, as usr/bin/graphyne.
                running=""
                for p in $(pgrep -f -- "--reopen-session"); do
                    e="$(readlink "/proc/$p/exe" 2>/dev/null)"
                    [[ "$e" == */usr/bin/graphyne ]] && running="$(dirname "$e")"
                done
                report "Running the new AppImage" "$([[ -f "$running/UPDATE-MARKER" ]] && echo 1 || echo 0)" "${running:-no process}: UPDATE-MARKER $([[ -f "$running/UPDATE-MARKER" ]] && echo present || echo missing)"
            fi
            for _ in $(seq 30); do [[ -e "$data/update" ]] || break; sleep 1; done
            report "After the update: user plugin kept, nothing left over" "$([[ -f "$config/plugins/my-own/plugin.json" && ! -e "$data/update" ]] && echo 1 || echo 0)" "plugins: $(ls "$config/plugins" | tr '\n' ' ')$([[ -e "$data/update" ]] && echo "; update/ left")"
            [[ -n "$pid" ]] && { kill $pid 2>/dev/null; for _ in $(seq 10); do kill -0 $pid 2>/dev/null || break; sleep 1; done; }
        fi
    fi
fi
kill $pid 2>/dev/null; wait $pid 2>/dev/null
unset GRAPHYNE_UPDATE_URL GRAPHYNE_UPDATE_CURRENT GRAPHYNE_UPDATE_ELEVATE
kill $wm 2>/dev/null

# ---------------------------------------------------------------- removing (.deb)
if [[ "$kind" == deb ]]; then
    sudo apt-get remove -y graphyne > "$out/apt-remove.log" 2>&1
    code=$?
    left="$(ls -d /opt/graphyne /usr/bin/graphyne /usr/share/applications/graphyne.desktop /usr/share/icons/hicolor/256x256/apps/graphyne.png 2>/dev/null | tr '\n' ' ')"
    report "Remove with apt" "$([[ $code == 0 && -z "$left" ]] && echo 1 || echo 0)" "exit code $code${left:+; still there: $left}"
    report "Removing keeps the user's data" "$([[ -f "$data/session.json" && -d "$config/plugins/my-own" ]] && echo 1 || echo 0)" "~/.local/share/graphyne/session.json, ~/.config/graphyne/plugins"
fi

grep -HE "panicked|\bERROR\b" "$out"/project.log "$out"/update.log | grep -v "Found no xinput mouse pointers" > "$out/log-errors.txt"
report "No panics or errors in the logs" "$([[ ! -s "$out/log-errors.txt" ]] && echo 1 || echo 0)" "$(wc -l < "$out/log-errors.txt") lines"

summary "Graphyne $version, $kind, on a clean Linux runner ($(. /etc/os-release && echo "$PRETTY_NAME"))"
exit $((failed > 0))
