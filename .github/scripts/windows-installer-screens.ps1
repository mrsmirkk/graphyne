# The installer's wizard as a user goes through it, one screenshot per window: the
# "for me / for everyone" question, the licence, the folder, the language page (Python and
# JavaScript ticked), the integration choices, the summary, the language tools' console, the last
# page and Graphyne's first start. Driven through UI Automation (the buttons by their names), in
# the wizard language given. Windows PowerShell 5.1 (UI Automation's .NET assemblies).
#   windows-installer-screens.ps1 -Setup Graphyne-...-setup.exe -Out screens [-Lang ru|en]
param([Parameter(Mandatory)][string]$Setup, [string]$Out = "installer-screens", [string]$Lang = "ru")
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing
$A = [System.Windows.Automation.AutomationElement]
$root = $A::RootElement
$failed = 0
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Mouse {
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    public static void Click(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
}
'@
$names = @{
    ru = @{ Me = "только для меня"; Accept = "^Я принимаю"; Next = "^Далее"; Install = "^Установить$"; Finish = "^Завершить$" }
    en = @{ Me = "me only"; Accept = "^I accept"; Next = "^Next"; Install = "^Install$"; Finish = "^Finish$" }
}[$Lang]

function Note([string]$text) { Write-Host $text; $text | Out-File "$Out\steps.txt" -Append -Encoding utf8 }
function Fail([string]$text) { $script:failed++; Note "FAIL $text" }

function Top-Windows { $root.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition) }
# A window of the installer (setup.exe runs its wizard as Graphyne-...-setup.tmp) with a title
# matching, or any of its windows for "".
function Wait-Window([string]$pattern, [int]$seconds = 60) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $deadline) {
        $setupPids = @(Get-Process | Where-Object { $_.ProcessName -like "Graphyne-*-setup*" } | ForEach-Object { $_.Id })
        $w = Top-Windows | Where-Object { $setupPids -contains $_.Current.ProcessId -and $_.Current.Name -match $pattern -and $_.Current.BoundingRectangle.Width -gt 100 } | Select-Object -First 1
        if ($w) { return $w }
        Start-Sleep -Milliseconds 500
    }
    return $null
}
# An enabled control of `win` whose name matches (the & of its access key left out).
function Wait-Control($win, [string]$pattern, [int]$seconds = 20) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $deadline) {
        # Buttons, radio buttons and check boxes before the labels with the same words.
        $c = $win.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) |
            Where-Object { ($_.Current.Name -replace "&", "") -match $pattern -and $_.Current.IsEnabled } |
            Sort-Object { if ($_.Current.ControlType.ProgrammaticName -match "Button|RadioButton|CheckBox|ListItem") { 0 } else { 1 } } |
            Select-Object -First 1
        if ($c) { return $c }
        Start-Sleep -Milliseconds 400
    }
    return $null
}
function Press($win, [string]$pattern, [string]$what) {
    $c = Wait-Control $win $pattern
    if (-not $c) { Fail "no '$what' ($pattern)"; return $false }
    $p = $null
    if ($c.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke() }
    elseif ($c.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { $p.Select() }
    elseif ($c.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$p)) { $p.Toggle() }
    else {
        # No pattern to press it by (a task dialog's command link): a click in its middle.
        $r = $c.Current.BoundingRectangle
        [Mouse]::Click([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
    }
    Note "pressed: $what ($($c.Current.ControlType.ProgrammaticName) '$($c.Current.Name)')"
    Start-Sleep -Milliseconds 1200
    return $true
}
function Shot-Rect($r, [string]$name) {
    $x = [int]$r.X; $y = [int]$r.Y; $w = [int]$r.Width; $h = [int]$r.Height
    if ($w -le 0 -or $h -le 0) { Fail "no window to capture for $name"; return }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($x, $y, 0, 0, $bmp.Size)
    $bmp.Save("$Out\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Note "screenshot: $name.png"
}
function Shot-Window($win, [string]$name) { Start-Sleep -Milliseconds 600; Shot-Rect $win.Current.BoundingRectangle $name }
function Shot-Screen([string]$name) { Shot-Rect ([System.Windows.Forms.Screen]::PrimaryScreen.Bounds) $name }

# Started as Explorer would (not silently; directly, without the "Run this file?" prompt a
# downloaded file gets on the runner, which has nobody to answer it).
$psi = New-Object System.Diagnostics.ProcessStartInfo (Resolve-Path $Setup).Path
$psi.Arguments = "/LANG=$Lang /LOG=`"$Out\setup.log`""
$psi.UseShellExecute = $false
$proc = [System.Diagnostics.Process]::Start($psi)

# 1. For me or for everyone.
$dlg = Wait-Window "" 60
if (-not $dlg) { Fail "no setup window"; exit 1 }
Shot-Window $dlg "01-for-whom"
Press $dlg $names.Me "install for me only" | Out-Null

# 2. The wizard: licence, folder, languages, integration, summary.
Start-Sleep -Seconds 2
$wiz = Wait-Window "Graphyne" 60
if (-not $wiz) { Fail "no wizard window"; Shot-Screen "stuck"; exit 1 }
Note "wizard: $($wiz.Current.Name)"
Press $wiz $names.Accept "accept the licence" | Out-Null
Shot-Window $wiz "02-licence"
Press $wiz $names.Next "Next" | Out-Null
Shot-Window $wiz "03-folder"
Press $wiz $names.Next "Next" | Out-Null
Shot-Window $wiz "04-languages"
# Tick Python and JavaScript / TypeScript with the mouse (the list takes no focus from UI
# Automation): by their items when the list shows them, else by their rows, the 2nd and 3rd
# after the group's own line.
$all = $wiz.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
$list = $all | Where-Object { $_.Current.ClassName -match "CheckListBox" } | Select-Object -First 1
if ($list) {
    $lr = $list.Current.BoundingRectangle
    foreach ($row in @(@{ Name = "^Python"; Index = 1 }, @{ Name = "^JavaScript"; Index = 2 })) {
        $item = $all | Where-Object { $_.Current.Name -match $row.Name -and $_.Current.BoundingRectangle.Height -gt 0 } | Select-Object -First 1
        if ($item) {
            $r = $item.Current.BoundingRectangle
            $y = [int]($r.Y + $r.Height / 2)
        } else {
            # Rows of about 17 px (at 100 %), the group's own line first.
            $y = [int]($lr.Y + 3 + 17 * ($row.Index + 0.5))
        }
        [Mouse]::Click([int]($lr.X + 60), $y)
        Note "clicked: $($row.Name) at y=$y$(if ($item) { ' (its item)' } else { ' (its row)' })"
        Start-Sleep -Milliseconds 500
    }
    Shot-Window $wiz "05-languages-ticked"
} else { Fail "no language list" }
Press $wiz $names.Next "Next" | Out-Null
Shot-Window $wiz "06-integration"
Press $wiz $names.Next "Next" | Out-Null
Shot-Window $wiz "07-ready"
Press $wiz $names.Install "Install" | Out-Null

# 3. The language tools in their console, then the last page.
$console = $null
$deadline = (Get-Date).AddSeconds(120)
while ((Get-Date) -lt $deadline -and -not $console) {
    $console = Top-Windows | Where-Object { $_.Current.ClassName -match "ConsoleWindowClass|CASCADIA_HOSTING_WINDOW_CLASS" } | Select-Object -First 1
    if (-not $console) { Start-Sleep -Milliseconds 500 }
}
if ($console) {
    Start-Sleep -Seconds 15
    Shot-Screen "08-language-tools"
} else { Note "no console window seen (the tools may have finished already)" }
$finish = $null
$deadline = (Get-Date).AddMinutes(15)
while ((Get-Date) -lt $deadline -and -not $finish) {
    $wiz = Wait-Window "Graphyne" 5
    if ($wiz) { $finish = Wait-Control $wiz $names.Finish 2 }
}
if (-not $finish) { Fail "the last page didn't come"; Shot-Screen "stuck"; exit 1 }
Shot-Window $wiz "09-finished"
Press $wiz $names.Finish "Finish" | Out-Null

# 4. Graphyne starts (the last page's "Launch Graphyne" is ticked).
Start-Sleep -Seconds 10
Shot-Screen "10-graphyne"
$started = Get-Process graphyne -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$env:LOCALAPPDATA\Programs\Graphyne\*" }
if (-not $started) { Fail "Graphyne didn't start after Finish" }
$started | Stop-Process -Force -ErrorAction SilentlyContinue
Note "done, $failed failure(s)"
exit [int]($failed -gt 0)
