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
if (-not $files) { Write-Host "No crash dumps."; exit 0 }
$cdb = @("${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe", "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x86\cdb.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
New-Item -ItemType Directory -Force $Out | Out-Null
$i = 0
foreach ($dump in $files) {
    $i++
    $text = Join-Path $Out "crash-$i.txt"
    if (-not $cdb) { "cdb (Windows SDK debugging tools) isn't installed: $($dump.Name) not read." | Out-File $text; continue }
    $sym = if ($Symbols -and (Test-Path $Symbols)) { (Resolve-Path $Symbols).Path } else { "" }
    # .effmach x86: a 32-bit process's stack in a dump read by the 64-bit cdb.
    & $cdb -z $dump.FullName -y "$sym;srv*$env:RUNNER_TEMP\symcache*https://msdl.microsoft.com/download/symbols" -c ".symopt+0x40; .effmach x86; .ecxr; kn 60; .effmach amd64; .ecxr; kn 60; !analyze -v; q" 2>&1 | Out-File $text -Encoding utf8
    Write-Host "== $($dump.Name) -> $text"
    Get-Content $text | Select-String -Pattern "ExceptionCode|EXCEPTION_CODE_STR|FAILURE_BUCKET_ID|STACK_TEXT|^[0-9a-f]{2} [0-9a-f`]+ [0-9a-f`]+ " | Select-Object -First 45 | ForEach-Object { Write-Host $_.Line }
}
