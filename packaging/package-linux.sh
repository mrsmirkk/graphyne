#!/usr/bin/env bash
# Builds and packages the Linux (x64) release of Graphyne into dist/:
#   Graphyne-<version>-linux-x64.tar.gz   portable folder
#   Graphyne-<version>-linux-x64.deb      Debian, Ubuntu, Mint... (/opt/graphyne, /usr/bin/graphyne,
#                                         the menu entry; apt installs the libraries it needs)
#   Graphyne-<version>-linux-x64.AppImage one file that runs on most distributions
# The .deb needs dpkg-deb and dpkg-shlibdeps (dpkg-dev); the AppImage appimagetool
# ($APPIMAGETOOL or on PATH; $APPIMAGE_RUNTIME, a type2 runtime file, saves it a download).
# Usage:  packaging/package-linux.sh [--skip-build] [--all]   (--all: fail without those tools)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

skip_build=false all=false
for arg in "$@"; do
    case "$arg" in
        --skip-build) skip_build=true ;;
        --all) all=true ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done
if ! $skip_build; then
    cargo build --release --locked
fi

# "path+file:///…/crates/graphyne#0.1.0-alpha.22" (or "…#graphyne@0.1.0-alpha.22").
version="$(cargo pkgid -p graphyne | sed 's/.*[#@]//')"
name="Graphyne-$version-linux-x64"
dist="$root/dist"
out="$dist/$name"
rm -rf "$out"
mkdir -p "$out"

install -m 755 target/release/graphyne "$out/graphyne"
# The release profile drops the debug info but keeps the symbol table (as the Windows .exe
# doesn't, its symbols being in a .pdb): the package needs neither.
strip "$out/graphyne"
cp packaging/README.md LICENSE "$out/"
cp assets/app-icon/graphyne-256.png "$out/graphyne.png"
install -m 755 packaging/linux/install-desktop-entry.sh "$out/install-desktop-entry.sh"

# Example extensions → plugins/ next to graphyne. Grammar projects (grammar/Cargo.toml) are
# built and their library copied in as lib<extension>.so.
plugins="$out/plugins"
mkdir -p "$plugins"
cp extensions/README.md "$plugins/"
for ext in extensions/*/; do
    id="$(basename "$ext")"
    cp -r "$ext" "$plugins/$id"
    rm -rf "$plugins/$id/grammar"
    if [[ -f "$ext/grammar/Cargo.toml" ]]; then
        (cd "$ext/grammar" && cargo build --release)
        lib="$(find "$ext/grammar/target/release" -maxdepth 1 -name '*.so' | head -n 1)"
        [[ -n "$lib" ]] || { echo "grammar build left no library: $id" >&2; exit 1; }
        cp "$lib" "$plugins/$id/lib$id.so"
    fi
done

# Third-party notices: icon licences + every crate linked into the Linux build.
notices="$out/THIRD-PARTY-NOTICES.md"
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
    echo "Dependencies of the Linux build, including build-time crates (proc-macros, build scripts)."
    echo "Licence texts are available in each crate's source on https://crates.io."
    echo "MPL-2.0 components (nucleo, nucleo-matcher, option-ext) are used unmodified; their source code"
    echo "is available at https://crates.io and in their upstream repositories."
    echo "gpui (Apache-2.0, Zed Industries) and xattr (MIT or Apache-2.0, Steven Allen) are used with"
    echo "small local changes; they are listed in third_party/gpui/GRAPHYNE-CHANGES.md and"
    echo "third_party/xattr/GRAPHYNE-CHANGES.md of the Graphyne sources."
    echo
    echo "| Crate | Licence |"
    echo "| --- | --- |"
    cargo tree -p graphyne -e normal,build --target x86_64-unknown-linux-gnu --prefix none --format "{p}|{l}" |
        grep -v '(\*)' | grep '|' | sed -e 's/ (proc-macro)//' -e 's| (/[^)]*)||' | sort -u |
        awk -F'|' '{ gsub(/^ +| +$/, "", $1); gsub(/^ +| +$/, "", $2); print "| " $1 " | " $2 " |" }'
} > "$notices"

tarball="$dist/$name.tar.gz"
rm -f "$tarball"
tar -czf "$tarball" -C "$dist" "$name"
(cd "$dist" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")

size() { du -m "$1" | cut -f1; }
echo "Packaged $tarball"
echo "  graphyne $(size "$out/graphyne") MB, tar.gz $(size "$tarball") MB, $(grep -c '^| [^C-]' "$notices") crates listed"
echo "  sha256 $(cut -d' ' -f1 "$dist/$name.tar.gz.sha256")"

missing() {
    if $all; then echo "$1" >&2; exit 1; fi
    echo "$1: skipped"
}

# The .deb: the same files in /opt/graphyne, graphyne on PATH, the menu entry and its icon.
if command -v dpkg-deb >/dev/null && command -v dpkg-shlibdeps >/dev/null; then
    deb_root="$dist/$name.deb-root"
    rm -rf "$deb_root"
    mkdir -p "$deb_root/DEBIAN" "$deb_root/opt" "$deb_root/usr/bin" "$deb_root/usr/share/applications" "$deb_root/usr/share/icons/hicolor/256x256/apps"
    cp -a "$out" "$deb_root/opt/graphyne"
    # The package makes the menu entry itself.
    rm "$deb_root/opt/graphyne/install-desktop-entry.sh"
    ln -s /opt/graphyne/graphyne "$deb_root/usr/bin/graphyne"
    install -m 644 packaging/linux/graphyne.desktop "$deb_root/usr/share/applications/graphyne.desktop"
    install -m 644 assets/app-icon/graphyne-256.png "$deb_root/usr/share/icons/hicolor/256x256/apps/graphyne.png"
    # The libraries graphyne and the grammar libraries link to, as package names...
    work="$(mktemp -d)"
    mkdir "$work/debian"
    printf 'Source: graphyne\n\nPackage: graphyne\nArchitecture: amd64\n' > "$work/debian/control"
    mapfile -t elves < <(find "$deb_root/opt/graphyne" -type f \( -name graphyne -o -name '*.so' \))
    shlibs="$(cd "$work" && dpkg-shlibdeps -O "${elves[@]}" 2>/dev/null | sed -n 's/^shlibs:Depends=//p')"
    rm -rf "$work"
    [[ -n "$shlibs" ]] || { echo "dpkg-shlibdeps found no libraries" >&2; exit 1; }
    # ...and the ones it opens while running (Vulkan, keyboard layouts on X11, Wayland), curl for
    # updates and the tools it downloads.
    depends="$shlibs, libvulkan1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-xcb1, curl"
    # Debian sorts "~" before anything: 0.1.0~beta.2 < 0.1.0.
    cat > "$deb_root/DEBIAN/control" <<EOF
Package: graphyne
Version: ${version/-/\~}
Architecture: amd64
Maintainer: mr.smirk <mrsmirkk@users.noreply.github.com>
Section: devel
Priority: optional
Homepage: https://github.com/mrsmirkk/graphyne
Installed-Size: $(du -sk "$deb_root" | cut -f1)
Depends: $depends
Recommends: git, mesa-vulkan-drivers, pkexec | policykit-1
Description: lightweight IDE
 Graphyne is a fast, native code editor written in Rust: language servers, a
 debugger, Git, a terminal and database tools built in, extensions in Lua.
EOF
    deb="$dist/$name.deb"
    rm -f "$deb"
    dpkg-deb --root-owner-group -Zxz --build "$deb_root" "$deb" >/dev/null
    rm -rf "$deb_root"
    (cd "$dist" && sha256sum "$name.deb" > "$name.deb.sha256")
    echo "Packaged $deb ($(size "$deb") MB)"
    echo "  Depends: $depends"
    echo "  sha256 $(cut -d' ' -f1 "$dist/$name.deb.sha256")"
else
    missing "No .deb: dpkg-deb and dpkg-shlibdeps (dpkg-dev) aren't installed"
fi

# The AppImage: the folder as usr/bin, started through AppRun; its desktop entry and icon at the
# top, as appimagetool wants them.
appimagetool="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [[ -n "$appimagetool" ]]; then
    appdir="$dist/$name.AppDir"
    rm -rf "$appdir"
    mkdir -p "$appdir/usr"
    cp -a "$out" "$appdir/usr/bin"
    # Menu entries for an AppImage are made by the user's AppImage tool, not by this script.
    rm "$appdir/usr/bin/install-desktop-entry.sh"
    ln -s usr/bin/graphyne "$appdir/AppRun"
    install -m 644 packaging/linux/graphyne.desktop "$appdir/graphyne.desktop"
    install -m 644 assets/app-icon/graphyne-256.png "$appdir/graphyne.png"
    ln -s graphyne.png "$appdir/.DirIcon"
    appimage="$dist/$name.AppImage"
    rm -f "$appimage"
    runtime=()
    [[ -n "${APPIMAGE_RUNTIME:-}" ]] && runtime=(--runtime-file "$APPIMAGE_RUNTIME")
    # appimagetool is an AppImage itself: unpacked to run where FUSE isn't available (CI).
    ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$appimagetool" --no-appstream "${runtime[@]}" "$appdir" "$appimage" >/dev/null
    rm -rf "$appdir"
    (cd "$dist" && sha256sum "$name.AppImage" > "$name.AppImage.sha256")
    echo "Packaged $appimage ($(size "$appimage") MB)"
    echo "  sha256 $(cut -d' ' -f1 "$dist/$name.AppImage.sha256")"
else
    missing "No AppImage: appimagetool isn't installed (https://github.com/AppImage/appimagetool)"
fi
