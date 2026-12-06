#!/usr/bin/env bash
# Adds Graphyne to the application menu (for this user): a .desktop entry that starts the
# graphyne next to this script, and its icon. Run it again after moving the folder.
# Remove with:  install-desktop-entry.sh --remove
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
entry="$data/applications/graphyne.desktop"
icon="$data/icons/hicolor/256x256/apps/graphyne.png"

if [[ "${1:-}" == "--remove" ]]; then
    rm -f "$entry" "$icon"
    echo "Removed $entry"
    exit 0
fi

mkdir -p "$(dirname "$entry")" "$(dirname "$icon")"
cp "$here/graphyne.png" "$icon"
# Exec paths with spaces must be quoted; backslashes, quotes, ` and $ escaped inside.
exec_path="$(printf '%s' "$here/graphyne" | sed -e 's/[\\"`$]/\\&/g')"
cat > "$entry" <<EOF
[Desktop Entry]
Type=Application
Name=Graphyne
GenericName=Code Editor
Comment=A lightweight IDE
Exec="$exec_path" %F
Icon=graphyne
Terminal=false
Categories=Development;IDE;TextEditor;
StartupWMClass=graphyne
StartupNotify=true
EOF
command -v update-desktop-database >/dev/null && update-desktop-database "$(dirname "$entry")" >/dev/null 2>&1 || true
echo "Added $entry"
