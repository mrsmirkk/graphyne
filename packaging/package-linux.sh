#!/usr/bin/env bash
# Builds and packages a portable Linux (x64) release of Graphyne into dist/.
# Usage:  packaging/package-linux.sh [--skip-build]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

if [[ "${1:-}" != "--skip-build" ]]; then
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
