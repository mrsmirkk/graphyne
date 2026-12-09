#!/usr/bin/env bash
# Graphyne's update on Linux, end to end without a network: an "installed" folder (its graphyne a
# real program, running while the update happens, and a plugin the user installed) and a newer
# package made as packaging/package-linux.sh makes it, listed in a local release list (file://
# URLs). update_check (crates/graphyne-core/examples) finds it, downloads it with curl, checks its
# SHA-256, unpacks it with tar and puts its files over the folder. Then the same into a folder
# Graphyne can't write to, which must be refused with nothing changed.
#   linux-update.sh <update_check binary>
set -uo pipefail
check="$(realpath "$1")"
work="$(mktemp -d)"
failed=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; failed=$((failed + 1)); }

# A Graphyne folder of `version`: graphyne prints its version (or is `real`, a copy of a running
# program), the menu-entry script, a bundled extension.
folder() { # dir version [real]
    local dir="$1" v="$2"
    mkdir -p "$dir/plugins/zig"
    if [[ -n "${3:-}" ]]; then
        cp "$(command -v sleep)" "$dir/graphyne"
    else
        printf '#!/bin/sh\necho "graphyne %s"\n' "$v" > "$dir/graphyne"
    fi
    chmod 755 "$dir/graphyne"
    printf '#!/bin/sh\necho "desktop entry %s"\n' "$v" > "$dir/install-desktop-entry.sh"
    chmod 755 "$dir/install-desktop-entry.sh"
    echo "readme $v" > "$dir/README.md"
    printf '{ "id": "zig", "version": "%s" }\n' "$v" > "$dir/plugins/zig/plugin.json"
}

installed="$work/apps/Graphyne-9.9.8-linux-x64"
folder "$installed" 9.9.8 real
mkdir -p "$installed/plugins/my-own"
echo '{ "id": "my-own", "version": "0.1.0" }' > "$installed/plugins/my-own/plugin.json"

name=Graphyne-9.9.9-linux-x64
folder "$work/new/$name" 9.9.9
pkg="$work/$name.tar.gz"
tar -czf "$pkg" -C "$work/new" "$name"
sha="$(sha256sum "$pkg" | cut -d' ' -f1)"
cat > "$work/releases.json" <<JSON
[{"tag_name":"v9.9.9","draft":false,"html_url":"file://$work","assets":[
  {"name":"$name.tar.gz","browser_download_url":"file://$pkg","size":$(stat -c%s "$pkg"),"digest":"sha256:$sha"}]}]
JSON
export GRAPHYNE_UPDATE_URL="file://$work/releases.json" GRAPHYNE_UPDATE_CURRENT=9.9.8

# The installed graphyne is running (as it is when the user clicks Update).
"$installed/graphyne" 300 &
running=$!
sleep 0.5

"$check" "$installed" "$work/download" || fail "update_check exited with $?"

out="$("$installed/graphyne" 2>&1)"
[[ "$out" == "graphyne 9.9.9" ]] && pass "the new graphyne runs (executable kept)" || fail "graphyne after the update: '$out'"
[[ -x "$installed/install-desktop-entry.sh" && "$("$installed/install-desktop-entry.sh")" == "desktop entry 9.9.9" ]] && pass "install-desktop-entry.sh replaced, still executable" || fail "install-desktop-entry.sh: $(ls -l "$installed/install-desktop-entry.sh")"
grep -q '"9.9.9"' "$installed/plugins/zig/plugin.json" && pass "the bundled extension updated" || fail "plugins/zig: $(cat "$installed/plugins/zig/plugin.json")"
[[ -f "$installed/plugins/my-own/plugin.json" ]] && pass "the user's own extension kept" || fail "plugins/my-own is gone"
kill -0 $running 2>/dev/null && pass "the running copy kept running through the update" || fail "the running graphyne died"
kill $running 2>/dev/null; wait $running 2>/dev/null
left="$(find "$installed" -name '*.old-update' | tr '\n' ' ')"
[[ -z "$left" ]] && pass "no replaced files left behind" || fail "left: $left"
[[ ! -e "$work/download" ]] || [[ -z "$(ls -A "$work/download" 2>/dev/null)" ]] || echo "note: download folder kept: $(ls "$work/download")"

# A folder the user can't write to (unpacked by root into /opt, say): refused, nothing changed.
locked="$work/opt/Graphyne-9.9.8-linux-x64"
folder "$locked" 9.9.8
chmod -R a-w "$locked"
before="$(cd "$locked" && find . -type f -exec sha256sum {} + | sort)"
msg="$("$check" "$locked" "$work/download2" 2>&1)"
code=$?
after="$(cd "$locked" && find . -type f -exec sha256sum {} + | sort)"
if [[ $code != 0 && "$msg" == *"can't write to"* && "$before" == "$after" ]]; then
    pass "a read-only folder is refused and left as it was: ${msg##*FAIL }"
else
    fail "read-only folder: exit $code, '$msg', $([[ "$before" == "$after" ]] && echo unchanged || echo CHANGED)"
fi
chmod -R u+w "$locked"

[[ $failed == 0 ]] && echo "PASS Linux update: 9.9.8 -> 9.9.9 over a running copy, user extension kept, read-only folder refused"
exit $((failed > 0))
