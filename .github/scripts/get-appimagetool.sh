#!/usr/bin/env bash
# Downloads the AppImage tools at pinned versions, checked against their SHA-256, into <dir>,
# and prints APPIMAGETOOL=… and APPIMAGE_RUNTIME=… (for $GITHUB_ENV).
#   get-appimagetool.sh <dir> >> "$GITHUB_ENV"
set -euo pipefail
dir="$1"
mkdir -p "$dir"
fetch() { # url sha256 file
    curl -fsSL --retry 3 -o "$dir/$3" "$1"
    echo "$2  $dir/$3" | sha256sum -c --quiet - >&2
}
# appimagetool 1.9.1 and the type2 runtime of 2025-11-08 (static: the AppImage needs no libfuse2).
fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 appimagetool
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d runtime-x86_64
chmod +x "$dir/appimagetool"
echo "APPIMAGETOOL=$(cd "$dir" && pwd)/appimagetool"
echo "APPIMAGE_RUNTIME=$(cd "$dir" && pwd)/runtime-x86_64"
