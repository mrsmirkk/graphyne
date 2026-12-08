#!/usr/bin/env bash
# Builds and packages a macOS release of Graphyne into dist/: Graphyne.app in a zip.
# Usage:  packaging/package-macos.sh <arm64|x64> [--skip-build]
# Runs on macOS (Xcode command-line tools; rsvg-convert from librsvg for the icon). The app
# is signed ad hoc only (no Developer ID): macOS asks before its first start.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

arch="${1:?usage: package-macos.sh <arm64|x64> [--skip-build]}"
case "$arch" in
    arm64) triple=aarch64-apple-darwin ;;
    x64) triple=x86_64-apple-darwin ;;
    *) echo "unknown architecture: $arch" >&2; exit 2 ;;
esac
# The oldest macOS the build runs on (gpui needs 10.15.7; Metal on Apple Silicon starts at 11).
export MACOSX_DEPLOYMENT_TARGET=11.0

if [[ "${2:-}" != "--skip-build" ]]; then
    cargo build --release --locked --target "$triple"
fi

# "path+file:///…/crates/graphyne#0.1.0-alpha.22" (or "…#graphyne@0.1.0-alpha.22").
version="$(cargo pkgid -p graphyne | sed 's/.*[#@]//')"
short_version="$(echo "$version" | sed 's/-.*//')"
name="Graphyne-$version-macos-$arch"
dist="$root/dist"
out="$dist/$name"
app="$out/Graphyne.app"
rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

install -m 755 "target/$triple/release/graphyne" "$app/Contents/MacOS/graphyne"
strip -x "$app/Contents/MacOS/graphyne"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Graphyne</string>
    <key>CFBundleDisplayName</key>
    <string>Graphyne</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.mrsmirkk.graphyne</string>
    <key>CFBundleExecutable</key>
    <string>graphyne</string>
    <key>CFBundleIconFile</key>
    <string>graphyne</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$short_version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>MIT License</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

# The icon: every size of an .iconset, drawn from the SVG.
iconset="$out/graphyne.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    rsvg-convert -w "$size" -h "$size" assets/app-icon/graphyne.svg -o "$iconset/icon_${size}x${size}.png"
    rsvg-convert -w $((size * 2)) -h $((size * 2)) assets/app-icon/graphyne.svg -o "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/graphyne.icns"
rm -rf "$iconset"

cp packaging/README.md LICENSE "$app/Contents/Resources/"

# Example extensions → Contents/Resources/plugins; Graphyne copies them into
# ~/.config/graphyne/plugins at start. Grammar projects (grammar/Cargo.toml) are built and
# their library copied in as lib<extension>.dylib.
plugins="$app/Contents/Resources/plugins"
mkdir -p "$plugins"
cp extensions/README.md "$plugins/"
for ext in extensions/*/; do
    id="$(basename "$ext")"
    cp -r "$ext" "$plugins/$id"
    rm -rf "$plugins/$id/grammar"
    if [[ -f "$ext/grammar/Cargo.toml" ]]; then
        (cd "$ext/grammar" && cargo build --release --target "$triple")
        lib="$(find "$ext/grammar/target/$triple/release" -maxdepth 1 -name '*.dylib' | head -n 1)"
        [[ -n "$lib" ]] || { echo "grammar build left no library: $id" >&2; exit 1; }
        cp "$lib" "$plugins/$id/lib$id.dylib"
    fi
done

# Third-party notices: icon licences + every crate linked into the macOS build.
notices="$app/Contents/Resources/THIRD-PARTY-NOTICES.md"
{
    echo "# Third-party notices"
    echo
    echo "Graphyne $version is MIT-licensed (see LICENSE) and bundles the following third-party components."
    echo
    echo "## UI icons: Lucide (ISC)"
    echo
    cat assets/icons/NOTICE.md
    echo "## File icons: Material Icon Theme (MIT)"
    echo
    echo '```'
    cat assets/file-icons/LICENSE
    echo '```'
    echo
    echo "## Fonts: JetBrains Mono 2.304 and Inter 4.1 (SIL OFL 1.1)"
    echo
    echo "Built into the program (https://github.com/JetBrains/JetBrainsMono, https://github.com/rsms/inter)."
    echo
    echo '```'
    cat assets/fonts/JetBrainsMono-OFL.txt
    echo '```'
    echo
    echo '```'
    cat assets/fonts/Inter-OFL.txt
    echo '```'
    echo
    echo "## SQLite (public domain)"
    echo
    echo "The SQLite engine (https://sqlite.org, public domain) is compiled in through the rusqlite and"
    echo "libsqlite3-sys crates for the Database panel."
    echo
    echo "## Example extensions"
    echo
    echo "plugins/zig: grammar library and highlights query from tree-sitter-zig 1.1.2 (MIT,"
    echo "https://github.com/tree-sitter-grammars/tree-sitter-zig). plugins/nord-theme: colours after"
    echo "the Nord palette (MIT, https://www.nordtheme.com)."
    echo
    echo "## Rust crates"
    echo
    echo "Dependencies of the macOS build, including build-time crates (proc-macros, build scripts)."
    echo "Licence texts are available in each crate's source on https://crates.io."
    echo "MPL-2.0 components (nucleo, nucleo-matcher, option-ext) are used unmodified; their source code"
    echo "is available at https://crates.io and in their upstream repositories."
    echo "gpui (Apache-2.0, Zed Industries) and xattr (MIT or Apache-2.0, Steven Allen) are used with"
    echo "small local changes; they are listed in third_party/gpui/GRAPHYNE-CHANGES.md and"
    echo "third_party/xattr/GRAPHYNE-CHANGES.md of the Graphyne sources."
    echo
    echo "| Crate | Licence |"
    echo "| --- | --- |"
    cargo tree -p graphyne -e normal,build --target "$triple" --prefix none --format "{p}|{l}" |
        grep -v '(\*)' | grep '|' | sed -e 's/ (proc-macro)//' -e 's| (/[^)]*)||' | sort -u |
        awk -F'|' '{ gsub(/^ +| +$/, "", $1); gsub(/^ +| +$/, "", $2); print "| " $1 " | " $2 " |" }'
} > "$notices"

# Ad-hoc signature over the whole bundle (no identity): Apple Silicon runs nothing unsigned,
# and a bundle whose seal doesn't match its files is reported as "damaged".
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

zip="$dist/$name.zip"
rm -f "$zip"
# No resource forks, extended attributes or quarantine flags in the zip: Graphyne unpacks it
# itself when it updates.
ditto -c -k --norsrc --noextattr --noqtn --keepParent "$app" "$zip"
(cd "$dist" && shasum -a 256 "$name.zip" > "$name.zip.sha256")

size() { du -sm "$1" | cut -f1; }
echo "Packaged $zip"
echo "  Graphyne.app $(size "$app") MB, zip $(size "$zip") MB, $(grep -c '^| [^C-]' "$notices") crates listed"
echo "  sha256 $(cut -d' ' -f1 "$dist/$name.zip.sha256")"
