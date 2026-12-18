# Crash dumps of graphyne.exe on a Windows runner: -Enable before a check makes Windows keep one
# for each crash (Windows Error Reporting's LocalDumps) in <Dumps>; afterwards, each dump's
# stack (cdb from the Windows SDK, with graphyne.pdb from <Symbols>) goes to <Out>\crash-N.txt and
# its first lines to the log.
#   windows-crash-stacks.ps1 -Enable -Dumps crash-dumps
#   windows-crash-stacks.ps1 -Dumps crash-dumps -Symbols symbols -Out release-check
param([switch]$Enable, [string]$Dumps = "crash-dumps", [string]$Symbols = "", [string]$Out = ".")
New-Item -ItemType Directory -Force $Dumps | Out-Null
$Dumps = (Resolve-Path $Dumps).Path
if ($Enable) {
    $wer = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"
    Set-ItemProperty $wer -Name Disabled -Value 0 -Type DWord -ErrorAction SilentlyContinue
    Set-ItemProperty $wer -Name DontShowUI -Value 1 -Type DWord -ErrorAction SilentlyContinue
    foreach ($root in "HKLM:\SOFTWARE", "HKLM:\SOFTWARE\WOW6432Node") {
        $key = "$root\Microsoft\Windows\Windows Error Reporting\LocalDumps\graphyne.exe"
        New-Item -Force $key | Out-Null
        New-ItemProperty $key -Name DumpFolder -Value $Dumps -PropertyType ExpandString -Force | Out-Null
        New-ItemProperty $key -Name DumpType -Value 1 -PropertyType DWord -Force | Out-Null
        New-ItemProperty $key -Name DumpCount -Value 5 -PropertyType DWord -Force | Out-Null
    }
    Write-Host "Crash dumps of graphyne.exe go to $Dumps"
    exit 0
}
$files = @(Get-ChildItem $Dumps -Filter *.dmp -ErrorAction SilentlyContinue)
# Dumps the release check wrote of a Graphyne that didn't quit (windows-release-smoke.ps1).
$hangs = @(Get-ChildItem $Out -Filter hang-*.dmp -ErrorAction SilentlyContinue)
if (-not $files -and -not $hangs) { Write-Host "No crash dumps."; exit 0 }
$cdb = @("${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe", "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x86\cdb.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
New-Item -ItemType Directory -Force $Out | Out-Null
foreach ($dump in $hangs) {
    $text = Join-Path $Out ($dump.BaseName + ".txt")
    if (-not $cdb) { "cdb (Windows SDK debugging tools) isn't installed: $($dump.Name) not read." | Out-File $text; continue }
    $sym = if ($Symbols -and (Test-Path $Symbols)) { (Resolve-Path $Symbols).Path } else { "" }
    $symPath = "$sym;srv*$env:RUNNER_TEMP\symcache*https://msdl.microsoft.com/download/symbols"
    $image = if ($sym) { @("-i", $sym) } else { @() }
    # Written by a 64-bit PowerShell: an x86 Graphyne's own stacks are behind the WOW64 switch.
    $mach = if ($dump.BaseName -like "*-x86") { ".effmach x86;" } else { "" }
    & $cdb -z $dump.FullName -y $symPath @image -c ".lines -e;$mach~*kn 30;q" 2>&1 | Out-File $text -Encoding utf8
    Write-Host "== $($dump.Name) -> $text"
    Get-Content $text | Select-String -Pattern "^\s*\.?\s*\d+\s+Id:|graphyne" | Select-Object -First 60 | ForEach-Object { Write-Host $_.Line }
}
$i = 0
foreach ($dump in $files) {
    $i++
    $text = Join-Path $Out "crash-$i.txt"
    if (-not $cdb) { "cdb (Windows SDK debugging tools) isn't installed: $($dump.Name) not read." | Out-File $text; continue }
    $sym = if ($Symbols -and (Test-Path $Symbols)) { (Resolve-Path $Symbols).Path } else { "" }
    $symPath = "$sym;srv*$env:RUNNER_TEMP\symcache*https://msdl.microsoft.com/download/symbols"
    $image = if ($sym) { @("-i", $sym) } else { @() }
    & $cdb -z $dump.FullName -y $symPath @image -c ".lines -e;.ecxr;kn 40;!analyze -v;q" 2>&1 | Out-File $text -Encoding utf8
    # The code around the first return address in graphyne.exe: the call that went wrong.
    $ret = Get-Content $text | Select-String -Pattern '^[0-9a-f]{2} [0-9a-f]{8} ([0-9a-f]{8}) ' | Select-Object -First 1
    if ($ret) {
        $addr = $ret.Matches[0].Groups[1].Value
        "`n==== code before $addr ====" | Out-File $text -Append -Encoding utf8
        & $cdb -z $dump.FullName -y $symPath @image -c ".lines -e;ub $addr L40;u $addr L8;.ecxr;r;dps @esp-0x40 L0x30;q" 2>&1 | Out-File $text -Append -Encoding utf8
    }
    Write-Host "== $($dump.Name) -> $text"
    Get-Content $text | Select-String -Pattern "ExceptionCode|EXCEPTION_CODE_STR|FAILURE_BUCKET_ID|STACK_TEXT|^[0-9a-f]{2} [0-9a-f`]+ [0-9a-f`]+ " | Select-Object -First 45 | ForEach-Object { Write-Host $_.Line }
}
