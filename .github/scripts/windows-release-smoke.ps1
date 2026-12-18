# The Windows package on a clean machine, the way a new user meets it: the zip from a release
# (checked against the SHA-256 GitHub lists and the .sha256 file) or a freshly built one, marked
# as downloaded, unpacked and graphyne.exe started with nothing set up (its data goes to the usual
# %APPDATA%\Graphyne). Then the main paths with a screenshot each: Welcome, a project, Go to
# File, the terminal, Run, Settings, Plugins, quitting, the session coming back and (for a
# package) updating itself through the card. Results go to <out-dir>; the run fails when
# Graphyne exits early or a step's check doesn't hold.
#   windows-release-smoke.ps1 -Tag v0.1.0-alpha.22 -Out smoke
#   windows-release-smoke.ps1 -Package dist\Graphyne-...-windows-x64.zip -Out smoke
#   windows-release-smoke.ps1 -Setup dist\Graphyne-...-windows-x64-setup.exe -Out smoke
#   windows-release-smoke.ps1 -Build target\debug\graphyne.exe -Out smoke   (a build, no package)
# -Setup installs for the current user, checks what the installer set up (Start menu, PATH,
# Explorer's menu, the uninstall entry) and `graphyne --install-tools`, updates through the
# installer of a newer version, and uninstalls. It builds that installer, so Inno Setup 6 has to
# be installed.
# -Setup … -AllUsers installs for everyone (Program Files) instead. Graphyne is then started as a
# user without administrator rights would have it (the runner's own processes are elevated), so
# it can't write to its folder: extensions go to ~/.config/graphyne/plugins. The update runs
# elevated, as after the UAC prompt.
# -Arch x86 takes the 32-bit build of a release (-Tag); a package's own name says which it is.
param([string]$Tag = "", [string]$Out = "smoke", [string]$Build = "", [string]$Package = "", [string]$Setup = "", [switch]$AllUsers, [ValidateSet("x64", "x86")][string]$Arch = "x64")
$ErrorActionPreference = "Stop"
$repo = "mrsmirkk/graphyne"
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$work = Join-Path $env:RUNNER_TEMP "graphyne-release"
New-Item -ItemType Directory -Force $work | Out-Null
$results = New-Object System.Collections.Generic.List[string]
$failed = 0
# A program started directly (CreateProcess, as a launcher or Graphyne's own update does; not
# ShellExecute, which asks "Run this file?" for a downloaded one and waits for a click nobody
# gives here), waited for at most $seconds. Its exit code, or $null when it was killed.
function Invoke-Program([string]$path, [string]$arguments, [int]$seconds) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo $path
    $psi.Arguments = $arguments
    $psi.UseShellExecute = $false
    $proc = [System.Diagnostics.Process]::Start($psi)
    if ($proc.WaitForExit($seconds * 1000)) { return $proc.ExitCode }
    $proc.Kill()
    return $null
}
function Report([string]$step, [bool]$ok, [string]$note = "") {
    $line = "| $step | $(if ($ok) { '✅' } else { '❌' }) | $note |"
    $script:results.Add($line)
    Write-Host "$(if ($ok) { 'PASS' } else { 'FAIL' }) $step $note"
    if (-not $ok) { $script:failed++ }
}

# ---------------------------------------------------------------- the package
if ($Build) {
    $exe = Get-Item $Build
    $version = "build"
} elseif ($Setup) {
    $source = Get-Item $Setup
    $name = $source.Name
    $version = $name -replace "^Graphyne-(.*)-windows-x(64|86)-setup\.exe$", '$1'
    if ($name -match "-windows-(x64|x86)-setup\.exe$") { $Arch = $Matches[1] }
    Copy-Item $source.FullName, "$($source.FullName).sha256" $work
    $setupExe = Join-Path $work $name
    $hash = (Get-FileHash $setupExe -Algorithm SHA256).Hash.ToLower()
    $file = ((Get-Content "$setupExe.sha256" -Raw).Trim() -split "\s+")[0].ToLower()
    Report "Installer $name ($([math]::Round($source.Length / 1MB, 1)) MB)" ($hash -eq $file) "SHA-256 $hash; .sha256 has $file"
    # As from a browser.
    Set-Content -Path $setupExe -Stream Zone.Identifier -Value "[ZoneTransfer]`r`nZoneId=3"
    $mode = if ($AllUsers) { "/ALLUSERS" } else { "/CURRENTUSER" }
    $code = Invoke-Program $setupExe "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART $mode /COMPONENTS= /TASKS=addtopath,contextmenu /LOG=`"$Out\setup-install.log`"" 300
    # Where an install for the current user and one for everyone put things.
    if ($AllUsers) {
        $appDir = "$env:ProgramFiles\Graphyne"
        $root = "HKLM:"
        $startMenu = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Graphyne.lnk"
        $pathScope = "Machine"
    } else {
        $appDir = "$env:LOCALAPPDATA\Programs\Graphyne"
        $root = "HKCU:"
        $startMenu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Graphyne.lnk"
        $pathScope = "User"
    }
    $exe = Get-Item "$appDir\graphyne.exe" -ErrorAction SilentlyContinue
    $installStep = if ($AllUsers) { "Install for everyone (Program Files)" } else { "Install for the current user (no administrator rights)" }
    Report $installStep ($code -eq 0 -and $exe -and (Test-Path "$appDir\unins000.exe")) "exit code $(if ($null -eq $code) { 'none: still running after 5 minutes, killed (see setup-install.log)' } else { $code }); $($appDir): $((Get-ChildItem $appDir -ErrorAction SilentlyContinue | ForEach-Object { $_.Name }) -join ', ')"
    if (-not $exe) { exit 1 }
    $uninstallKey = "$root\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2687A74A-0E4A-41C1-B15D-80D239D453E9}_is1"
    $entry = Get-ItemProperty $uninstallKey -ErrorAction SilentlyContinue
    Report "Apps & features entry" ($entry -and $entry.DisplayVersion -eq $version -and $entry.DisplayName -eq "Graphyne") "$(if ($entry) { "$($entry.DisplayName) $($entry.DisplayVersion), $($entry.UninstallString)" } else { 'none' })"
    $shortcut = $startMenu
    $target = if (Test-Path $shortcut) { (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath } else { "" }
    Report "Start menu shortcut" ($target -eq $exe.FullName) "Graphyne.lnk -> $target"
    $userPath = [Environment]::GetEnvironmentVariable("Path", $pathScope)
    Report "On the $(if ($AllUsers) { "system's" } else { "user's" }) PATH" (($userPath -split ";") -contains $appDir) "$appDir $(if (($userPath -split ';') -contains $appDir) { 'in' } else { 'not in' }) PATH"
    $appPath = (Get-ItemProperty "$root\Software\Microsoft\Windows\CurrentVersion\App Paths\graphyne.exe" -ErrorAction SilentlyContinue).'(default)'
    $menu = (Get-ItemProperty "$root\Software\Classes\Directory\shell\Graphyne\command" -ErrorAction SilentlyContinue).'(default)'
    $menuBg = (Get-ItemProperty "$root\Software\Classes\Directory\Background\shell\Graphyne\command" -ErrorAction SilentlyContinue).'(default)'
    Report "Win+R graphyne, Explorer's Open with Graphyne" ($appPath -eq $exe.FullName -and $menu -match [regex]::Escape($exe.FullName) -and $menuBg -match "%V") "App Paths: $appPath; folder: $menu; background: $menuBg"
    $notices = Join-Path $appDir "THIRD-PARTY-NOTICES.md"
    $noticeText = if (Test-Path $notices) { Get-Content $notices -Raw -Encoding UTF8 } else { "" }
    Report "Licences installed" ($noticeText -match "JetBrains Mono 2\.304 and Inter 4\.1") "THIRD-PARTY-NOTICES.md"
    # The language page's command, for languages whose toolchain the runner has (Node.js, Python):
    # their debuggers and language servers, into a separate data folder. (Checked once: with the
    # install for the current user.)
    if (-not $AllUsers) {
    $toolsState = Join-Path $work "tools-state"
    $env:GRAPHYNE_STATE_DIR = $toolsState
    $t = Start-Process $exe.FullName -ArgumentList @("--install-tools", "javascript,python", "--no-wait") -PassThru -RedirectStandardOutput "$Out\install-tools.out" -RedirectStandardError "$Out\install-tools.log"
    if (-not $t.WaitForExit(900000)) { $t.Kill() }
    Remove-Item Env:GRAPHYNE_STATE_DIR
    $toolsOut = Get-Content "$Out\install-tools.out" -Raw -ErrorAction SilentlyContinue
    $summaryLines = ($toolsOut -split "`n" | Where-Object { $_ -match "^\s+(ok|FAILED)\s" } | ForEach-Object { $_.Trim() }) -join "; "
    Report "graphyne --install-tools javascript,python" ($t.ExitCode -eq 0 -and $toolsOut -match "ok\s+JavaScript / TypeScript debugger: js-debug" -and $toolsOut -match "ok\s+Python debugger: debugpy") "exit code $($t.ExitCode): $summaryLines"
    }
} else {
if ($Package) {
    $source = Get-Item $Package
    $name = $source.Name
    $version = $name -replace "^Graphyne-(.*)-windows-x(64|86)\.zip$", '$1'
    if ($name -match "-windows-(x64|x86)\.zip$") { $Arch = $Matches[1] }
    Copy-Item $source.FullName, "$($source.FullName).sha256" $work
    $zip = Join-Path $work $name
    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    $file = ((Get-Content "$zip.sha256" -Raw).Trim() -split "\s+")[0].ToLower()
    Report "Package $name ($([math]::Round($source.Length / 1MB, 1)) MB)" ($hash -eq $file) "SHA-256 $hash; .sha256 has $file"
} else {
    if (-not $Tag) { $Tag = (gh api "repos/$repo/releases?per_page=1" --jq ".[0].tag_name") }
    $version = $Tag.TrimStart("v")
    $name = "Graphyne-$version-windows-$Arch.zip"
    $asset = gh api "repos/$repo/releases/tags/$Tag" --jq ".assets[] | select(.name == `"$name`")" | ConvertFrom-Json
    gh release download $Tag -R $repo -p $name -p "$name.sha256" -D $work --clobber
    $zip = Join-Path $work $name
    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    $listed = ($asset.digest -replace "^sha256:", "").ToLower()
    $file = ((Get-Content "$zip.sha256" -Raw).Trim() -split "\s+")[0].ToLower()
    Report "Download $name ($([math]::Round($asset.size / 1MB, 1)) MB)" ($hash -eq $listed -and $hash -eq $file) "SHA-256 $hash; GitHub lists $listed, .sha256 has $file"
}
# As from a browser: the zip carries the internet zone mark, like a real download.
Set-Content -Path $zip -Stream Zone.Identifier -Value "[ZoneTransfer]`r`nZoneId=3"
$app = Join-Path $work "app"
Expand-Archive $zip -DestinationPath $app -Force
$exe = Get-ChildItem $app -Recurse -Filter graphyne.exe | Select-Object -First 1
Report "Unpack" ($null -ne $exe) $(if ($exe) { $exe.FullName.Replace($work, "<work>") } else { "no graphyne.exe" })
if (-not $exe) { exit 1 }
$files = (Get-ChildItem $exe.Directory -Recurse -File | ForEach-Object { $_.FullName.Substring($exe.Directory.FullName.Length + 1) }) -join ", "
"package: $files" | Out-File "$Out\package.txt"
$notices = Join-Path $exe.Directory "THIRD-PARTY-NOTICES.md"
$noticeText = if (Test-Path $notices) { Get-Content $notices -Raw -Encoding UTF8 } else { "" }
Report "Licences in the package" ($noticeText -match "JetBrains Mono 2\.304 and Inter 4\.1" -and $noticeText -notmatch "\([A-Za-z]:\\") "THIRD-PARTY-NOTICES.md lists the fonts, no build paths"
}

# The build is the one the package's name says: graphyne.exe's PE header names its machine.
if (-not $Build) {
    $bytes = [System.IO.File]::ReadAllBytes($exe.FullName)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    $machine = [BitConverter]::ToUInt16($bytes, $pe + 4)
    $built = @{ 0x8664 = "x64"; 0x14C = "x86" }[[int]$machine]
    Report "graphyne.exe is the $Arch build" ($built -eq $Arch) "PE machine 0x$('{0:X}' -f $machine) ($built)"
}

# ---------------------------------------------------------------- driving the window
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Win {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    public static uint ForegroundPid() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p; }
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
    public static IntPtr[] Windows(uint pid) {
        var list = new System.Collections.Generic.List<IntPtr>();
        EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero);
        return list.ToArray();
    }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    public static void Click(int x, int y) {
        SetCursorPos(x, y); System.Threading.Thread.Sleep(300);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero); mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(300); SetCursorPos(5, 5);
    }
    public static string Title(IntPtr h) { var s = new System.Text.StringBuilder(256); GetWindowText(h, s, 256); return s.ToString(); }
    public static void Front(IntPtr h) {
        // A background process may not take the foreground; an Alt press lets it.
        keybd_event(0x12, 0, 0, UIntPtr.Zero); keybd_event(0x12, 0, 2, UIntPtr.Zero);
        SetForegroundWindow(h);
    }
}
"@
# A program started without administrator rights, as a user who isn't elevated runs it: the
# runner's token with the Administrators group for deny only (Safer's "Normal User" level).
# stdout and stderr go to files; the environment is this script's.
Add-Type @"
using System;
using System.IO;
using System.Runtime.InteropServices;
public static class Lowered {
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool SaferCreateLevel(uint scope, uint level, uint flags, out IntPtr h, IntPtr reserved);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool SaferComputeTokenFromLevel(IntPtr level, IntPtr inToken, out IntPtr outToken, uint flags, IntPtr reserved);
    [DllImport("advapi32.dll")] static extern bool SaferCloseLevel(IntPtr h);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] static extern bool SetHandleInformation(IntPtr h, uint mask, uint flags);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct STARTUPINFO {
        public int cb; public string lpReserved, lpDesktop, lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
        public short wShowWindow, cbReserved2; public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CreateProcessAsUser(IntPtr token, string app, System.Text.StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    public static int Start(string exe, string args, string stdout, string stderr) {
        IntPtr level, token;
        if (!SaferCreateLevel(2, 0x20000, 1, out level, IntPtr.Zero)) throw new System.ComponentModel.Win32Exception();
        try { if (!SaferComputeTokenFromLevel(level, IntPtr.Zero, out token, 0, IntPtr.Zero)) throw new System.ComponentModel.Win32Exception(); }
        finally { SaferCloseLevel(level); }
        using (var o = new FileStream(stdout, FileMode.Create, FileAccess.Write, FileShare.ReadWrite))
        using (var e = new FileStream(stderr, FileMode.Create, FileAccess.Write, FileShare.ReadWrite)) {
            IntPtr ho = o.SafeFileHandle.DangerousGetHandle(), he = e.SafeFileHandle.DangerousGetHandle();
            SetHandleInformation(ho, 1, 1); SetHandleInformation(he, 1, 1);
            var si = new STARTUPINFO(); si.cb = Marshal.SizeOf(si); si.dwFlags = 0x100; si.hStdOutput = ho; si.hStdError = he;
            PROCESS_INFORMATION pi;
            var cmd = new System.Text.StringBuilder("\"" + exe + "\" " + args);
            bool ok = CreateProcessAsUser(token, exe, cmd, IntPtr.Zero, IntPtr.Zero, true, 0x400, IntPtr.Zero, Path.GetDirectoryName(exe), ref si, out pi);
            int err = Marshal.GetLastWin32Error();
            CloseHandle(token);
            if (!ok) throw new System.ComponentModel.Win32Exception(err);
            CloseHandle(pi.hThread); CloseHandle(pi.hProcess);
            return pi.dwProcessId;
        }
    }
}
"@
# Graphyne without administrator rights (an install for everyone, but for the update).
$lowered = [bool]$AllUsers
$shell = New-Object -ComObject WScript.Shell
function Shot([string]$name) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save("$Out\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}
Add-Type @"
using System;
using System.IO;
using System.Runtime.InteropServices;
public static class HangDump {
    [DllImport("dbghelp.dll", SetLastError = true)]
    static extern bool MiniDumpWriteDump(IntPtr process, uint pid, Microsoft.Win32.SafeHandles.SafeFileHandle file, uint type, IntPtr exception, IntPtr user, IntPtr callback);
    // Every thread's stack (MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules): enough to see
    // where a window that doesn't close is stuck.
    public static bool Write(IntPtr process, uint pid, string path) {
        using (var f = new FileStream(path, FileMode.Create)) {
            return MiniDumpWriteDump(process, pid, f.SafeFileHandle, 0x1020, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        }
    }
}
"@
# A Graphyne that doesn't quit: a dump of where its threads are, read by windows-crash-stacks.ps1.
function Save-HangDump($p, [string]$what) {
    try {
        $path = "$Out\hang-$what-$Arch.dmp"
        if ([HangDump]::Write($p.Handle, [uint32]$p.Id, $path)) { Write-Host "Hang dump: $path" } else { Write-Host "No hang dump: error $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    } catch { Write-Host "No hang dump: $_" }
}
function Keys([string]$keys, [int]$wait = 1500) { $shell.SendKeys($keys); Start-Sleep -Milliseconds $wait }
function Start-Graphyne([string]$log, [string[]]$arguments = @()) {
    $env:GRAPHYNE_STARTUP_TRACE = "1"
    $env:RUST_LOG = "info"
    $p = if ($script:lowered) {
             $q = Get-Process -Id ([Lowered]::Start($exe.FullName, ($arguments -join " "), "$Out\$log.out", "$Out\$log.log"))
             $null = $q.Handle   # kept open, for its exit code later
             $q
         } elseif ($arguments.Count) { Start-Process $exe.FullName -ArgumentList $arguments -PassThru -RedirectStandardError "$Out\$log.log" -RedirectStandardOutput "$Out\$log.out" }
         else { Start-Process $exe.FullName -PassThru -RedirectStandardError "$Out\$log.log" -RedirectStandardOutput "$Out\$log.out" }
    $deadline = (Get-Date).AddSeconds(40)
    while ((Get-Date) -lt $deadline -and -not $p.HasExited -and -not [Win]::Windows([uint32]$p.Id).Count) { Start-Sleep -Milliseconds 300 }
    Start-Sleep -Seconds 4
    $w = [Win]::Windows([uint32]$p.Id) | Select-Object -First 1
    if ($w) { [Win]::Front($w); Start-Sleep -Milliseconds 800 }
    return $p
}
function Alive($p, [string]$step) {
    if ($p.HasExited) { Report $step $false "graphyne.exe exited (code $($p.ExitCode))"; return $false }
    return $true
}
function Title($p) { ([Win]::Windows([uint32]$p.Id) | ForEach-Object { [Win]::Title($_) }) -join " / " }

# A project: Python and Rust files, a git repository.
$demo = Join-Path $work "demo"
New-Item -ItemType Directory -Force "$demo\src" | Out-Null
Set-Content "$demo\hello.py" "# Graphyne release check`nname = 'Windows'`nfor i in range(3):`n    print(f'Hello from {name} #{i}')`n"
Set-Content "$demo\src\main.rs" "fn main() {`n    println!(`"Hello from Rust`");`n}`n"
Set-Content "$demo\README.md" "# Demo`n`nA project for the release check.`n"
git -C $demo init -q; git -C $demo add .; git -C $demo -c user.name=ci -c user.email=ci@example.invalid commit -qm init

# 1. First start: Welcome.
$p = Start-Graphyne "welcome"
if (Alive $p "First start (Welcome)") {
    Shot "01-welcome"
    Report "First start (Welcome)" ((Title $p) -match "Welcome") "window: $(Title $p)"
}
if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
Start-Sleep -Seconds 1

# 2. A project window, Go to File, the terminal, Run, Settings, Plugins.
$p = Start-Graphyne "project" @("`"$demo`"")
if (Alive $p "Project window") {
    Shot "02-project"
    $first = Select-String -Path "$Out\project.log" -Pattern "first frame drawn" -SimpleMatch | Select-Object -First 1
    Report "Project window" ((Title $p) -match "demo") "window: $(Title $p); $(if ($first) { $first.Line.Trim() } else { 'no first-frame line' })"

    Keys "^k"; Keys "hello.py" 1000; Keys "{ENTER}" 2500
    Shot "03-editor"
    Report "Go to File (Ctrl+K) opens hello.py" (Alive $p "Go to File") "see 03-editor.png"

    Keys "+{F10}" 8000
    Shot "04-run"
    Report "Run hello.py (Shift+F10)" (Alive $p "Run") "see 04-run.png"
    # The .venv Graphyne made has the Python the status bar showed: `python` on PATH. Making it
    # can take a while on a busy runner ("Python: creating .venv..."), so wait for it.
    $deadline = (Get-Date).AddSeconds(90)
    while ((Get-Date) -lt $deadline -and -not (Test-Path "$demo\.venv\pyvenv.cfg")) { Start-Sleep -Seconds 1 }
    $cfg = Get-Content "$demo\.venv\pyvenv.cfg" -ErrorAction SilentlyContinue | Where-Object { $_ -match "^version" }
    $venvVersion = if ($cfg) { ($cfg -split "=")[1].Trim() } else { "" }
    $pathVersion = ((python --version) -split " ")[1]
    Report ".venv made from python on PATH" ($venvVersion -eq $pathVersion) ".venv $venvVersion, python on PATH $pathVersion, py -3 $(((py -3 --version) -split ' ')[1])"

    Keys "^j" 1500; Keys "^j" 3000
    Keys "echo graphyne-terminal-ok{ENTER}" 2500
    Shot "05-terminal"
    Report "Terminal (Ctrl+J)" (Alive $p "Terminal") "see 05-terminal.png"

    Keys "^," 2500
    Shot "06-settings"
    Report "Settings (Ctrl+,)" (Alive $p "Settings") "see 06-settings.png"

    Keys "{ESC}" 500
    Keys "^+o" 1500; Keys "Plugins" 1000; Keys "{ENTER}" 2500
    Shot "07-plugins"
    Report "Plugins page" (Alive $p "Plugins") "see 07-plugins.png"

    # Closing the window (in the editor Ctrl+Q is documentation): the session is saved.
    Keys "{ESC}" 500
    # Saving the session and ending the terminals can take a few seconds (a debug build on a
    # busy runner): up to 20 s, and how long it took.
    Keys "%{F4}" 0
    $quit = [Diagnostics.Stopwatch]::StartNew()
    $null = $p.WaitForExit(20000)
    Report "Quit (Alt+F4)" $p.HasExited "exit code $(if ($p.HasExited) { $p.ExitCode } else { 'still running' }) after $([int]$quit.Elapsed.TotalSeconds) s"
    if (-not $p.HasExited) { Shot "07-quit-stuck"; Save-HangDump $p "quit"; Stop-Process -Id $p.Id -Force }
}
Start-Sleep -Seconds 1

# The project's layout and the session are kept in %APPDATA%\Graphyne (Welcome alone writes nothing).
$data = "$env:APPDATA\Graphyne"
$kept = (Get-ChildItem $data -Recurse -File -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName.Substring($data.Length + 1) }) -join ", "
Report "Data folder" ((Test-Path "$data\session.json")) "%APPDATA%\Graphyne: $kept"

# Extensions: next to graphyne.exe, or in ~/.config/graphyne/plugins when Graphyne can't write
# there (an install for everyone, started without administrator rights).
$configPlugins = "$env:USERPROFILE\.config\graphyne\plugins"
$userPlugins = if ($AllUsers) { $configPlugins } else { Join-Path $exe.Directory.FullName "plugins" }
if ($AllUsers) {
    # The test's own premise: a program started this way can't write to Program Files.
    $probe = Join-Path $exe.Directory.FullName "write-probe.txt"
    $c = Get-Process -Id ([Lowered]::Start("$env:SystemRoot\System32\cmd.exe", "/c echo x> `"$probe`"", "$Out\probe.out", "$Out\probe.err"))
    $c.WaitForExit(10000) | Out-Null
    Report "Without administrator rights, the program folder is read-only" (-not (Test-Path $probe)) "$(if (Test-Path $probe) { 'cmd wrote ' + $probe } else { (Get-Content "$Out\probe.err" -Raw).Trim() })"
    Remove-Item $probe -ErrorAction SilentlyContinue
    $seeded = (Get-ChildItem $configPlugins -ErrorAction SilentlyContinue | ForEach-Object { $_.Name }) -join ", "
    Report "Bundled extensions copied to ~/.config/graphyne/plugins" (Test-Path "$configPlugins\nord-theme\plugin.json") "plugins: $(if ($seeded) { $seeded } else { 'none' })"
}
# An extension the user installs (not into a build's folder).
if (-not $Build) {
    New-Item -ItemType Directory -Force "$userPlugins\my-own" | Out-Null
    Set-Content "$userPlugins\my-own\plugin.json" '{ "id": "my-own", "name": "My own", "version": "0.1.0" }'
    Set-Content "$userPlugins\my-own\init.lua" "-- an extension the user installed"
}

# 3. A start without arguments reopens the project with its tabs.
$p = Start-Graphyne "reopen"
if (Alive $p "Session restored") {
    Shot "08-reopened"
    Report "Session restored" ((Title $p) -match "demo") "window: $(Title $p)"
    Stop-Process -Id $p.Id -Force
}
$loadedLine = Select-String -Path "$Out\reopen.log" -Pattern "extensions in " -SimpleMatch | Select-Object -First 1
$loadedText = if ($loadedLine) { $loadedLine.Line.Substring($loadedLine.Line.IndexOf("extensions in ")) } else { "" }
if (-not $Build) { Report "The user's extension loaded" ($loadedText.StartsWith("extensions in ${userPlugins}:") -and $loadedText -match "My own(,|$)") "$(if ($loadedText) { $loadedText.Replace($env:USERPROFILE, '~') } else { 'no extensions line' })" }

# 4. Updating itself, as a user does it (a package, not a build): a newer release (this package
# again as 9.9.9, with a marker file, in a local release list) brings up the card; Update, then
# Restart now. The new copy reopens the project; a plugin the user put next to graphyne.exe stays.
if (-not $Build) {
    Add-Type @'
public static class Pixels {
    // The centre of the rows of a w x h BGRA screenshot that have 40 or more pixels of the
    // colour rgb: the card's primary button. Null when there are none.
    public static int[] Button(byte[] px, int stride, int w, int h, int rgb) {
        int minX = int.MaxValue, maxX = -1, minY = int.MaxValue, maxY = -1;
        for (int y = 0; y < h; y++) {
            int n = 0, a = int.MaxValue, b = -1;
            for (int x = 0; x < w; x++) {
                int o = y * stride + x * 4;
                if (((px[o + 2] << 16) | (px[o + 1] << 8) | px[o]) == rgb) { n++; if (x < a) a = x; b = x; }
            }
            if (n >= 40) { if (y < minY) minY = y; maxY = y; if (a < minX) minX = a; if (b > maxX) maxX = b; }
        }
        return maxY < 0 ? null : new int[] { (minX + maxX) / 2, (minY + maxY) / 2 };
    }
}
'@
    # The screenshot is taken here (System.Drawing is already loaded) and only its bytes go to C#:
    # under pwsh 7.5 compiling against Bitmap needs assemblies Add-Type doesn't reference.
    function Find-Button([int]$x0, [int]$y0, [int]$w, [int]$h, [int]$rgb) {
        $bmp = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($x0, $y0, 0, 0, $bmp.Size)
        $g.Dispose()
        $data = $bmp.LockBits((New-Object System.Drawing.Rectangle 0, 0, $w, $h), [System.Drawing.Imaging.ImageLockMode]::ReadOnly, $bmp.PixelFormat)
        $bytes = New-Object byte[] ($data.Stride * $h)
        [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
        $stride = $data.Stride
        $bmp.UnlockBits($data); $bmp.Dispose()
        $at = [Pixels]::Button($bytes, $stride, $w, $h, $rgb)
        if ($at) { return @(($x0 + $at[0]), ($y0 + $at[1])) }
        return $null
    }
    # The card sits in the window's bottom-right corner; its primary button has the accent colour.
    function Click-Button($proc, [string]$step, [int]$seconds) {
        $at = $null
        for ($i = 0; $i -lt $seconds -and -not $at; $i++) {
            $h = [Win]::Windows([uint32]$proc.Id) | Select-Object -First 1
            if ($h) {
                [Win]::Front($h); Start-Sleep -Milliseconds 300
                $r = New-Object Win+RECT
                [Win]::GetWindowRect($h, [ref]$r) | Out-Null
                $x0 = [Math]::Max($r.Left, $r.Right - 470); $y0 = [Math]::Max($r.Top, $r.Bottom - 320)
                $at = Find-Button $x0 $y0 ($r.Right - $x0) ($r.Bottom - 20 - $y0) 0x3F86F6
            }
            if (-not $at) { Start-Sleep -Seconds 1 }
        }
        if (-not $at) { Report $step $false "no card button found"; return $false }
        [Win]::Click($at[0], $at[1])
        Report $step $true "clicked at $($at[0]),$($at[1])"
        return $true
    }

    $newName = "Graphyne-9.9.9-windows-$Arch"
    $newDir = Join-Path $work "new"
    if ($Setup) {
        # The installer of "9.9.9": the installed files again, with a marker file.
        New-Item -ItemType Directory -Force $newDir | Out-Null
        Get-ChildItem $exe.Directory | Where-Object { $_.Name -notlike "unins000.*" } | Copy-Item -Destination $newDir -Recurse
        Set-Content (Join-Path $newDir "UPDATE-MARKER.txt") "9.9.9"
        $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
        & $iscc /Q "/DAppVersion=9.9.9" "/DNumericVersion=9.9.9.0" "/DArch=$Arch" "/DSourceDir=$newDir" "/DOutputDir=$work" (Join-Path $PSScriptRoot "..\..\packaging\windows\graphyne.iss") | Out-Null
        $newZip = Join-Path $work "$newName-setup.exe"
        Report "Installer of 9.9.9 built" (Test-Path $newZip) "$(if (Test-Path $newZip) { "$([math]::Round((Get-Item $newZip).Length / 1MB, 1)) MB" } else { "ISCC exit code $LASTEXITCODE" })"
    } else {
        Expand-Archive $zip -DestinationPath $newDir -Force
        Set-Content (Join-Path $newDir "UPDATE-MARKER.txt") "9.9.9"
        $newZip = Join-Path $work "$newName.zip"
        Compress-Archive -Path (Join-Path $newDir "*") -DestinationPath $newZip -Force
    }
    $newSha = (Get-FileHash $newZip -Algorithm SHA256).Hash.ToLower()
    $fileUrl = { param($path) "file:///" + ($path -replace "\\", "/") }
    $list = Join-Path $work "releases.json"
    $json = '[{"tag_name":"v9.9.9","draft":false,"html_url":"' + (& $fileUrl $work) + '","assets":[{"name":"' + (Split-Path $newZip -Leaf) +
        '","browser_download_url":"' + (& $fileUrl $newZip) + '","size":' + (Get-Item $newZip).Length + ',"digest":"sha256:' + $newSha + '"}]}]'
    Set-Content $list $json -Encoding ascii
    $appDir = $exe.Directory.FullName
    # Updating an install for everyone takes administrator rights: the update's installer runs
    # after the UAC prompt. Here, Graphyne itself runs elevated for it.
    $lowered = $false

    $env:GRAPHYNE_UPDATE_URL = & $fileUrl $list
    $env:GRAPHYNE_UPDATE_CURRENT = "9.9.8"
    $p = Start-Graphyne "update"
    if (Alive $p "Update offered") {
        # The first check runs 20 s after the start.
        if (Click-Button $p "Update offered, Update clicked" 60) {
            Shot "09-update-card"
            $marker = Join-Path $appDir "UPDATE-MARKER.txt"
            if ($Setup) {
                # An installed copy downloads the installer, checks it, and runs it at Restart now.
                $downloaded = "$env:APPDATA\Graphyne\update\$newName-setup.exe"
                $deadline = (Get-Date).AddSeconds(60)
                while ((Get-Date) -lt $deadline -and -not (Test-Path $downloaded)) { Start-Sleep -Seconds 1 }
                Report "Installer downloaded and checked" ((Test-Path $downloaded) -and -not (Test-Path $marker)) "$(if (Test-Path $downloaded) { 'update\' + (Split-Path $downloaded -Leaf) } else { 'not downloaded' }); the folder isn't touched before Restart now"
            } else {
                $deadline = (Get-Date).AddSeconds(60)
                while ((Get-Date) -lt $deadline -and -not (Test-Path $marker)) { Start-Sleep -Seconds 1 }
                Report "Package checked and put in place" (Test-Path $marker) "UPDATE-MARKER.txt $(if (Test-Path $marker) { 'present' } else { 'missing' }) next to graphyne.exe"
            }
            Start-Sleep -Seconds 2
            Shot "10-update-ready"
            if (Click-Button $p "Restart now clicked" 20) {
                $p.WaitForExit(20000) | Out-Null
                $new = $null
                # The installer runs in between for an installed copy.
                $deadline = (Get-Date).AddSeconds($(if ($Setup) { 120 } else { 30 }))
                while ((Get-Date) -lt $deadline -and -not $new) {
                    $new = Get-Process graphyne -ErrorAction SilentlyContinue | Where-Object { $_.Id -ne $p.Id -and $_.Path -eq $exe.FullName } | Select-Object -First 1
                    if (-not $new) { Start-Sleep -Seconds 1 }
                }
                $deadline = (Get-Date).AddSeconds(30)
                while ($new -and (Get-Date) -lt $deadline -and -not [Win]::Windows([uint32]$new.Id).Count) { Start-Sleep -Milliseconds 500 }
                Start-Sleep -Seconds 4
                $t = if ($new) { Title $new } else { "" }
                # Nothing here brings it forward: the new copy has to come to the front itself.
                $front = $new -and [Win]::ForegroundPid() -eq [uint32]$new.Id
                Report "Restarted into the new copy, in front" ($p.HasExited -and $new -and $t -match "demo" -and $front) "old copy $(if ($p.HasExited) { "exited (code $($p.ExitCode))" } else { 'still running' }); new: $(if ($new) { $new.Id } else { 'none' }), window: $t, $(if ($front) { 'in front' } else { "behind (front: pid $([Win]::ForegroundPid()))" })"
                Shot "11-update-restarted"
                # The replaced graphyne.exe (running then) goes at the next start.
                Start-Sleep -Seconds 3
                $left = (Get-ChildItem $appDir -Recurse -Filter "*.old-update" | ForEach-Object { $_.Name }) -join ", "
                # The downloaded installer goes once it has exited (it started this copy).
                if ($Setup) {
                    $deadline = (Get-Date).AddSeconds(30)
                    while ((Get-Date) -lt $deadline -and (Test-Path "$env:APPDATA\Graphyne\update")) { Start-Sleep -Seconds 1 }
                }
                if (Test-Path "$env:APPDATA\Graphyne\update") { $left = "$left update\" }
                $plugins = (Get-ChildItem $userPlugins | ForEach-Object { $_.Name }) -join ", "
                Report "After the update: user plugin kept, nothing left over" ((Test-Path "$userPlugins\my-own\plugin.json") -and -not $left) "plugins: $plugins$(if ($left) { "; left: $left" })"
                if ($Setup) {
                    $entry = Get-ItemProperty $uninstallKey -ErrorAction SilentlyContinue
                    Report "Installed version now 9.9.9" ((Test-Path $marker) -and $entry.DisplayVersion -eq "9.9.9") "UPDATE-MARKER.txt $(if (Test-Path $marker) { 'present' } else { 'missing' }); Apps & features: $($entry.DisplayVersion)"
                }
                if ($new) { Stop-Process -Id $new.Id -Force }
            }
        }
    }
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    Remove-Item Env:GRAPHYNE_UPDATE_URL, Env:GRAPHYNE_UPDATE_CURRENT
}

# 5. Uninstalling (an installed copy): everything the installer added goes; the user's data stays.
if ($Setup) {
    Get-Process graphyne -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$appDir\*" } | Stop-Process -Force
    Start-Sleep -Seconds 1
    Invoke-Program "$appDir\unins000.exe" "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$Out\setup-uninstall.log`"" 120 | Out-Null
    # The uninstaller runs from a copy in %TEMP%: wait for it to finish.
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline -and ((Test-Path "$appDir\graphyne.exe") -or (Test-Path "$appDir\unins000.exe"))) { Start-Sleep -Seconds 1 }
    Start-Sleep -Seconds 2
    $userPath = [Environment]::GetEnvironmentVariable("Path", $pathScope)
    $gone = [ordered]@{
        "graphyne.exe" = -not (Test-Path "$appDir\graphyne.exe")
        "uninstall entry" = -not (Test-Path $uninstallKey)
        "Start menu" = -not (Test-Path $startMenu)
        "PATH" = -not (($userPath -split ";") -contains $appDir)
        "App Paths" = -not (Test-Path "$root\Software\Microsoft\Windows\CurrentVersion\App Paths\graphyne.exe")
        "Explorer menu" = -not (Test-Path "$root\Software\Classes\Directory\shell\Graphyne") -and -not (Test-Path "$root\Software\Classes\Directory\Background\shell\Graphyne")
    }
    $still = ($gone.GetEnumerator() | Where-Object { -not $_.Value } | ForEach-Object { $_.Key }) -join ", "
    $rest = if (Test-Path $appDir) { (Get-ChildItem $appDir -Recurse -File | ForEach-Object { $_.FullName.Substring($appDir.Length + 1) }) -join ", " } else { "folder removed" }
    Report "Uninstall removes what the installer added" (-not $still) "$(if ($still) { "still there: $still" } else { 'all gone' }); left in the folder: $rest"
    Report "Uninstall keeps the user's data" (Test-Path "$env:APPDATA\Graphyne\session.json") "%APPDATA%\Graphyne\session.json $(if (Test-Path "$env:APPDATA\Graphyne\session.json") { 'kept' } else { 'gone' })"
}

# The fonts that ship inside Graphyne are the ones used (the runner has neither installed).
$fonts = Select-String -Path "$Out\welcome.log" -Pattern "fonts: interface" -SimpleMatch | Select-Object -First 1
Report "Bundled fonts used (Inter, JetBrains Mono)" ($fonts -and $fonts.Line -match "interface Inter, code JetBrains Mono") "$(if ($fonts) { $fonts.Line.Trim() } else { 'no fonts line' })"

# Errors and panics in the logs.
$bad = Get-ChildItem "$Out\*.log" | Select-String -Pattern "panicked|\bERROR\b" | ForEach-Object { "$($_.Filename): $($_.Line)" }
Report "No panics or errors in the logs" (-not $bad) "$(@($bad).Count) lines"
$bad | Out-File "$Out\log-errors.txt"

$summary = @("### Graphyne $version on a clean Windows runner$(if ($Setup) { if ($AllUsers) { ': installed for everyone' } else { ': installed for the current user' } })", "", "| Step | Result | Note |", "|---|---|---|") + $results
$summary | Out-File "$Out\summary.md" -Encoding utf8
if ($env:GITHUB_STEP_SUMMARY) { $summary | Out-File $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8 }
exit [int]($failed -gt 0)
