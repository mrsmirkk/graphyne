#!/usr/bin/env bash
# Graphyne's update on macOS, end to end without a network: an "installed" Graphyne.app and a
# newer one zipped as packaging/package-macos.sh does it, listed in a local release list
# (file:// URLs). update_check (crates/graphyne-core/examples) finds it, downloads it, checks
# its SHA-256, unpacks it and swaps the bundles; the new bundle must keep its signature and run.
#   macos-update.sh <update_check binary>
set -euo pipefail
check="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
work="$(mktemp -d)"
case "$(uname -m)" in
    arm64) arch=arm64 ;;
    *) arch=x64 ;;
esac

# A bundle whose program prints its version (a shell script: enough for Gatekeeper's seal).
bundle() {
    local app="$1/Graphyne.app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    printf '#!/bin/sh\necho "graphyne %s"\n' "$2" > "$app/Contents/MacOS/graphyne"
    chmod 755 "$app/Contents/MacOS/graphyne"
    cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>graphyne</string>
<key>CFBundleIdentifier</key><string>io.github.mrsmirkk.graphyne</string>
<key>CFBundleShortVersionString</key><string>$2</string>
</dict></plist>
PLIST
    echo "readme $2" > "$app/Contents/Resources/README.md"
    codesign --force --deep --sign - "$app"
}

bundle "$work/Applications" 9.9.8
bundle "$work/new" 9.9.9
zip="$work/Graphyne-9.9.9-macos-$arch.zip"
ditto -c -k --norsrc --noextattr --noqtn --keepParent "$work/new/Graphyne.app" "$zip"
sha="$(shasum -a 256 "$zip" | cut -d' ' -f1)"
cat > "$work/releases.json" <<JSON
[{"tag_name":"v9.9.9","draft":false,"html_url":"file://$work","assets":[
  {"name":"Graphyne-9.9.9-macos-$arch.zip","browser_download_url":"file://$zip","size":$(stat -f%z "$zip"),"digest":"sha256:$sha"}]}]
JSON

GRAPHYNE_UPDATE_URL="file://$work/releases.json" GRAPHYNE_UPDATE_CURRENT=9.9.8 \
    "$check" "$work/Applications/Graphyne.app/Contents/MacOS" "$work/download"

app="$work/Applications/Graphyne.app"
[[ "$("$app/Contents/MacOS/graphyne")" == "graphyne 9.9.9" ]] || { echo "FAIL the bundle wasn't replaced"; exit 1; }
codesign --verify --deep --strict "$app" || { echo "FAIL the new bundle's signature doesn't hold after unpacking"; exit 1; }
[[ -d "$app.old-update" ]] || { echo "FAIL the old bundle wasn't kept as Graphyne.app.old-update"; exit 1; }
echo "PASS macOS update: Graphyne.app 9.9.8 -> 9.9.9, signature intact, the old bundle kept for the next start"
