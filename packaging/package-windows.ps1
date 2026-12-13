# Builds and packages a portable Windows release of Graphyne into dist\.
# Usage:  powershell -ExecutionPolicy Bypass -File packaging\package-windows.ps1 [-SkipBuild] [-Installer] [-Arch x64|x86]
# Also builds the installer (packaging\windows\graphyne.iss) when Inno Setup 6 is installed;
# -Installer makes a missing Inno Setup an error. -Arch x86 builds for 32-bit Windows
# (rustup target add i686-pc-windows-msvc).
param([switch]$SkipBuild, [switch]$Installer, [ValidateSet("x64", "x86")][string]$Arch = "x64")
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

$target = @{ x64 = "x86_64-pc-windows-msvc"; x86 = "i686-pc-windows-msvc" }[$Arch]
if (-not $SkipBuild) {
    # LuaJIT's msvcbuild.bat runs the helper tools it just built from the current folder;
    # this variable (set by some shells / agents) forbids that.
    Remove-Item Env:NoDefaultCurrentDirectoryInExePath -ErrorAction SilentlyContinue
    cargo build --release --target $target
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release --target $target failed" }
}

$meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
$version = ($meta.packages | Where-Object { $_.name -eq "graphyne" }).version
$name = "Graphyne-$version-windows-$Arch"
$dist = Join-Path $root "dist"
$out = Join-Path $dist $name
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null

Copy-Item (Join-Path $root "target\$target\release\graphyne.exe") $out
Copy-Item (Join-Path $root "packaging\README.md") $out
Copy-Item (Join-Path $root "LICENSE") $out

# Example extensions → plugins\ next to graphyne.exe. Grammar projects (grammar\Cargo.toml)
# are built and their library copied in as <extension>.dll.
$plugins = Join-Path $out "plugins"
New-Item -ItemType Directory -Force $plugins | Out-Null
Copy-Item (Join-Path $root "extensions\README.md") $plugins
foreach ($ext in Get-ChildItem (Join-Path $root "extensions") -Directory) {
    $dest = Join-Path $plugins $ext.Name
    Copy-Item -Recurse $ext.FullName $dest
    Remove-Item -Recurse -Force (Join-Path $dest "grammar") -ErrorAction SilentlyContinue
    $grammar = Join-Path $ext.FullName "grammar"
    if (Test-Path (Join-Path $grammar "Cargo.toml")) {
        Push-Location $grammar
        cargo build --release --target $target
        $ok = $LASTEXITCODE -eq 0
        Pop-Location
        if (-not $ok) { throw "grammar build failed: $($ext.Name)" }
        $dll = Get-ChildItem (Join-Path $grammar "target\$target\release\*.dll") | Select-Object -First 1
        Copy-Item $dll.FullName (Join-Path $dest "$($ext.Name).dll")
    }
}

# Third-party notices: icon licences + every crate linked into the Windows build.
$notices = New-Object System.Collections.Generic.List[string]
$notices.Add("# Third-party notices")
$notices.Add("")
$notices.Add("Graphyne $version is MIT-licensed (see LICENSE) and bundles the following third-party components.")
$notices.Add("")
$notices.Add("## UI icons: Lucide (ISC)")
$notices.Add("")
$notices.Add((Get-Content (Join-Path $root "assets\icons\NOTICE.md") -Raw -Encoding UTF8))
$notices.Add("## File icons: Material Icon Theme (MIT)")
$notices.Add("")
$notices.Add('```')
$notices.Add((Get-Content (Join-Path $root "assets\file-icons\LICENSE") -Raw -Encoding UTF8).Trim())
$notices.Add('```')
$notices.Add("")
$notices.Add("## Fonts: JetBrains Mono 2.304 and Inter 4.1 (SIL OFL 1.1)")
$notices.Add("")
$notices.Add("Built into the program (https://github.com/JetBrains/JetBrainsMono, https://github.com/rsms/inter).")
$notices.Add("")
foreach ($ofl in "JetBrainsMono-OFL.txt", "Inter-OFL.txt") {
    $notices.Add('```')
    $notices.Add((Get-Content (Join-Path $root "assets\fonts\$ofl") -Raw -Encoding UTF8).Trim())
    $notices.Add('```')
    $notices.Add("")
}
$notices.Add("## SQLite (public domain)")
$notices.Add("")
$notices.Add("The SQLite engine (https://sqlite.org, public domain) is compiled in through the rusqlite and")
$notices.Add("libsqlite3-sys crates for the Database panel.")
$notices.Add("")
$notices.Add("## Example extensions")
$notices.Add("")
$notices.Add("plugins\zig: grammar library and highlights query from tree-sitter-zig 1.1.2 (MIT,")
$notices.Add("https://github.com/tree-sitter-grammars/tree-sitter-zig). plugins\nord-theme: colours after")
$notices.Add("the Nord palette (MIT, https://www.nordtheme.com).")
$notices.Add("")
$notices.Add("## Rust crates")
$notices.Add("")
$notices.Add("Dependencies of the Windows build, including build-time crates (proc-macros, build scripts).")
$notices.Add("Licence texts are available in each crate's source on https://crates.io.")
$notices.Add("MPL-2.0 components (nucleo, nucleo-matcher, option-ext) are used unmodified; their source code")
$notices.Add("is available at https://crates.io and in their upstream repositories.")
$notices.Add("gpui (Apache-2.0, Zed Industries) is used with small local changes to its Windows platform code;")
$notices.Add("they are listed in third_party/gpui/GRAPHYNE-CHANGES.md of the Graphyne sources.")
$notices.Add("")
$crates = cargo tree -p graphyne -e normal,build --target $target --prefix none --format "{p}|{l}" |
    Where-Object { $_ -notmatch "\(\*\)" -and $_ -match "\|" } |
    ForEach-Object { ($_ -replace " \(proc-macro\)", "") -replace " \([A-Za-z]:\\.*?\)", "" } |
    Sort-Object -Unique
$notices.Add("| Crate | Licence |")
$notices.Add("| --- | --- |")
foreach ($c in $crates) {
    $parts = $c.Split("|")
    $notices.Add("| $($parts[0].Trim()) | $($parts[1].Trim()) |")
}
[System.IO.File]::WriteAllLines((Join-Path $out "THIRD-PARTY-NOTICES.md"), $notices, (New-Object System.Text.UTF8Encoding $false))

$zip = Join-Path $dist "$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $out "*") -DestinationPath $zip
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Set-Content -Path "$zip.sha256" -Value "$hash  $name.zip" -Encoding ascii

$exe = Get-Item (Join-Path $out "graphyne.exe")
Write-Output ("Packaged {0}" -f $zip)
Write-Output ("  graphyne.exe {0:N1} MB, zip {1:N1} MB, {2} crates listed" -f ($exe.Length / 1MB), ((Get-Item $zip).Length / 1MB), $crates.Count)
Write-Output ("  sha256 {0}" -f $hash)

# The installer: the same files, installed (Inno Setup 6).
$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") |
    Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if ($iscc) {
    # Windows' file version has four numbers, the last one growing from alpha to beta to the
    # release: 0.1.0-alpha.22 -> 0.1.0.22, 0.1.0-beta.1 -> 0.1.0.1001, 0.1.0-rc.2 -> 0.1.0.2002,
    # 0.1.0 -> 0.1.0.9000.
    $m = [regex]::Match($version, '^(\d+)\.(\d+)\.(\d+)(?:-([a-z]+)\.(\d+))?')
    $last = if (-not $m.Groups[4].Success) { 9000 } else { @{ alpha = 0; beta = 1000; rc = 2000 }[$m.Groups[4].Value] + [int]$m.Groups[5].Value }
    $numeric = "$($m.Groups[1].Value).$($m.Groups[2].Value).$($m.Groups[3].Value).$last"
    & $iscc /Q "/DAppVersion=$version" "/DNumericVersion=$numeric" "/DArch=$Arch" "/DSourceDir=$out" "/DOutputDir=$dist" (Join-Path $root "packaging\windows\graphyne.iss")
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed" }
    $setup = Join-Path $dist "$name-setup.exe"
    $setupHash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
    Set-Content -Path "$setup.sha256" -Value "$setupHash  $name-setup.exe" -Encoding ascii
    Write-Output ("Installer {0} ({1:N1} MB), sha256 {2}" -f $setup, ((Get-Item $setup).Length / 1MB), $setupHash)
} elseif ($Installer) {
    throw "Inno Setup 6 (ISCC.exe) isn't installed: https://jrsoftware.org/isinfo.php"
} else {
    Write-Output "No installer: Inno Setup 6 isn't installed (https://jrsoftware.org/isinfo.php)."
}
