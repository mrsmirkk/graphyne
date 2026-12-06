# Packages an example extension (extensions\<Name>) for the gallery
# (github.com/mrsmirkk/graphyne-extensions): dist\extensions\<name>-<version>.zip, or
# <name>-<version>-windows-x64.zip when it has a grammar (built here, for this platform only),
# plus its .sha256. Prints what goes into the catalog entry's "downloads".
#   powershell -File packaging\package-extension.ps1 -Name zig
# -From <folder> packages an extension kept elsewhere (the catalog repository's extensions\).
param([Parameter(Mandatory = $true)][string]$Name, [string]$From = "")
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$src = if ($From) { Join-Path $From $Name } else { Join-Path $root "extensions\$Name" }
if (-not (Test-Path (Join-Path $src "init.lua"))) { throw "no extension at $src" }
$version = (Get-Content (Join-Path $src "plugin.json") -Raw | ConvertFrom-Json).version
if (-not $version) { throw "plugin.json of $Name has no version" }

$out = Join-Path $root "dist\extensions"
$stageRoot = Join-Path $out "stage"
$stage = Join-Path $stageRoot $Name
Remove-Item -Recurse -Force $stageRoot -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Get-ChildItem $src | Where-Object { $_.Name -ne "grammar" } | Copy-Item -Destination $stage -Recurse

# A grammar project is built and its library put in as <name>.dll: native code, so the package
# is for this platform only.
$platform = "any"
$grammar = Join-Path $src "grammar"
if (Test-Path (Join-Path $grammar "Cargo.toml")) {
    Push-Location $grammar
    cargo build --release
    $ok = $LASTEXITCODE -eq 0
    Pop-Location
    if (-not $ok) { throw "grammar build failed: $Name" }
    $dll = Get-ChildItem (Join-Path $grammar "target\release\*.dll") | Select-Object -First 1
    Copy-Item $dll.FullName (Join-Path $stage "$Name.dll")
    $platform = "windows-x64"
}

$zipName = if ($platform -eq "any") { "$Name-$version.zip" } else { "$Name-$version-$platform.zip" }
$zip = Join-Path $out $zipName
Remove-Item $zip -ErrorAction SilentlyContinue
# The system's bsdtar writes zip entries with "/" (Compress-Archive of PowerShell 5 writes "\",
# which other systems' unzip take as part of the name). The folder <name>\ is inside.
& "$env:SystemRoot\System32\tar.exe" -a -cf $zip -C $stageRoot $Name
if ($LASTEXITCODE -ne 0) { throw "zip failed" }
Remove-Item -Recurse -Force $stageRoot

$sha = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
"$sha  $zipName" | Set-Content "$zip.sha256" -Encoding ascii
[ordered]@{ platform = $platform; file = $zipName; sha256 = $sha; size = (Get-Item $zip).Length } | ConvertTo-Json
