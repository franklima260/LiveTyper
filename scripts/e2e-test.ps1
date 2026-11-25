<#
.SYNOPSIS
  End-to-end test of the LiveTyper release build with real injected keys.

.DESCRIPTION
  The script starts livetyper.exe with LIVETYPER_TEST_AUDIO set to a WAV fixture, opens its own
  test window with a text box, holds the Talk Key with keybd_event, and reads the pasted text back
  from the text box. At the end it prints a verdict for each case and exits with 1 if a case failed.

  The script drives the real keyboard and clipboard of the desktop it runs on. To keep your own
  desktop free, run it in Windows Sandbox with scripts\e2e-sandbox.ps1.

  The script injects keys only while its test window is the foreground window. If the foreground
  window changes during a hold, the script pushes Escape (the app owns Escape during a Dictation)
  and releases the keys. That case then fails with "the focus moved".

  Dot-source the script to use the functions one by one:
      . .\scripts\e2e-test.ps1 -NoRun
  Or run the default case list:
      .\scripts\e2e-test.ps1 -Wav tests\fixtures\tts-15s.wav

.PARAMETER Exe
  The livetyper.exe to test. Default: target\release\livetyper.exe.

.PARAMETER Wav
  The 16 kHz mono WAV that plays in place of the microphone. The .txt file with the same name
  is the expected text.

.PARAMETER ShortWav
  The WAV for the Alt cases, which need only a short take.

.PARAMETER OutDir
  Folder for screenshots, results.json and verdict.json.

.PARAMETER Cases
  The test cases to run: idle, dictation, warm, tap, escape, image, alt-released, alt-stuck,
  alt-escape, quit.

.PARAMETER MaxWer
  The highest word error rate that passes.
#>
param(
    [string]$Exe = "",
    [string]$Wav = "tests\fixtures\tts-15s.wav",
    [string]$ShortWav = "tests\fixtures\tts-05s.wav",
    [string]$OutDir = "$env:TEMP\livetyper-e2e",
    [string[]]$Cases = @("idle", "dictation", "warm", "tap", "escape", "image", "alt-released", "alt-stuck", "alt-escape", "quit"),
    [int]$Screenshots = 3,
    [double]$MaxWer = 0.2,
    # The Talk Key that the script holds. The script writes it into the settings file.
    # The script then writes it to settings.toml and restores the file byte for byte at the end.
    [ValidateSet("Ctrl+Space", "Ctrl+Shift+Space")][string]$TalkKey = "Ctrl+Space",
    [switch]$NoRun
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $Root "target\release\livetyper.exe" }
$Exe = (Resolve-Path $Exe).Path
$Log = Join-Path $env:LOCALAPPDATA "LiveTyper\livetyper.log"
New-Item -ItemType Directory -Force $OutDir | Out-Null

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
if (-not ("E2E.Native" -as [type])) {
    Add-Type -Namespace E2E -Name Native -MemberDefinition @'
[DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
[DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
[DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool attach);
[DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, System.Text.StringBuilder l);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, string l);
[DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern short GetAsyncKeyState(int vk);
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
[DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
[DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
[DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
[StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
[StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
'@
}
if (-not ("E2E.Names" -as [type])) {
    Add-Type -Namespace E2E -Name Names -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, System.Text.StringBuilder s, int n);
'@
}
[E2E.Native]::SetProcessDPIAware() | Out-Null

<# "class: title" of a window, for the report. #>
function Get-WindowName([IntPtr]$h) {
    if ($h -eq [IntPtr]::Zero) { return "(none)" }
    $t = New-Object System.Text.StringBuilder 256; [E2E.Names]::GetWindowText($h, $t, 256) | Out-Null
    $c = New-Object System.Text.StringBuilder 256; [E2E.Names]::GetClassName($h, $c, 256) | Out-Null
    "$($c.ToString()): $($t.ToString())"
}

$VK_CONTROL = 0x11; $VK_SHIFT = 0x10; $VK_SPACE = 0x20; $VK_ESCAPE = 0x1B; $VK_ALT = 0x12; $VK_F24 = 0x87
$Sentinel = "SENTINEL-123"
$Settings = Join-Path $env:APPDATA "LiveTyper\settings.toml"
$SettingsBackup = "$Settings.e2e-backup"
$script:Mods = @($VK_CONTROL)

function Set-TalkKey([string]$combo) {
    $script:Mods = if ($combo -eq "Ctrl+Shift+Space") { @($VK_CONTROL, $VK_SHIFT) } else { @($VK_CONTROL) }
    if ($combo -eq "Ctrl+Space") { return }
    if (-not (Test-Path $SettingsBackup)) { Copy-Item $Settings $SettingsBackup }
    $text = Get-Content $SettingsBackup -Raw
    if ($text -match "(?m)^talk_key\s*=") { $text = $text -replace "(?m)^talk_key\s*=.*$", "talk_key = `"$combo`"" }
    else { $text = "talk_key = `"$combo`"`r`n" + $text }
    [IO.File]::WriteAllText($Settings, $text)
}

function Restore-Settings {
    if (Test-Path $SettingsBackup) { Copy-Item $SettingsBackup $Settings -Force; Remove-Item $SettingsBackup }
}
$KEYUP = 2

function Key([int]$vk, [bool]$up) {
    [E2E.Native]::keybd_event([byte]$vk, 0, $(if ($up) { $KEYUP } else { 0 }), [UIntPtr]::Zero)
}

function Get-LogLineCount { if (Test-Path $Log) { @(Get-Content $Log).Count } else { 0 } }
function Get-LogSince([int]$from) { @(Get-Content $Log | Select-Object -Skip $from | ForEach-Object { "$_" }) }

<# A LiveTyper that this script did not start, for example the installed one. Both would answer the Talk Key. #>
function Get-OtherApp { @(Get-Process livetyper -ErrorAction SilentlyContinue | Where-Object { $_.Path -ne $Exe }) }

function Stop-App {
    $tray = [E2E.Native]::FindWindow("LiveTyperTray", [NullString]::Value)
    if ($tray -ne [IntPtr]::Zero) { [E2E.Native]::PostMessage($tray, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
    $p = Get-Process livetyper -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe }
    if ($p) { $p | Wait-Process -Timeout 5 -ErrorAction SilentlyContinue }
    $alive = Get-Process livetyper -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe }
    [pscustomobject]@{ TrayFound = ($tray -ne [IntPtr]::Zero); ExitedCleanly = -not $alive }
}

function Start-App([string]$wavPath) {
    if (Get-OtherApp) { throw "Another LiveTyper is running ($((Get-OtherApp)[0].Path)). Quit it first, or run scripts\e2e-sandbox.ps1." }
    Get-Process livetyper -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe } | Stop-Process -Force
    Start-Sleep -Milliseconds 500
    $env:LIVETYPER_TEST_AUDIO = (Resolve-Path $wavPath).Path
    $p = Start-Process $Exe -PassThru
    Remove-Item Env:LIVETYPER_TEST_AUDIO
    $p
}

function Get-AppMemory {
    $p = Get-Process livetyper -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe }
    if (-not $p) { return $null }
    [pscustomobject]@{
        WorkingSetMB = [math]::Round($p.WorkingSet64 / 1MB, 1)
        PrivateMB    = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
        PeakWSMB     = [math]::Round($p.PeakWorkingSet64 / 1MB, 1)
    }
}

$TargetTitle = "LiveTyper E2E target"
<# The test window: a WinForms text box on its own STA thread in this process. Classic Notepad is
   not on every Windows 11 PC, and the Notepad app has no Edit control to read back. #>
function Start-TestTarget {
    $rs = [runspacefactory]::CreateRunspace(); $rs.ApartmentState = "STA"; $rs.Open()
    $ps = [powershell]::Create(); $ps.Runspace = $rs
    $ps.AddScript({
            param($title)
            Add-Type -AssemblyName System.Windows.Forms, System.Drawing
            $f = New-Object System.Windows.Forms.Form
            $f.Text = $title; $f.TopMost = $true; $f.StartPosition = "Manual"
            $f.Left = 100; $f.Top = 100; $f.Width = 1100; $f.Height = 600
            $t = New-Object System.Windows.Forms.TextBox
            $t.Multiline = $true; $t.Dock = "Fill"; $t.Font = New-Object System.Drawing.Font("Segoe UI", 14)
            $f.Controls.Add($t)
            [System.Windows.Forms.Application]::Run($f)
        }).AddArgument($TargetTitle) | Out-Null
    $ps.BeginInvoke() | Out-Null
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 100 -and $hwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 100
        $hwnd = [E2E.Native]::FindWindow([NullString]::Value, $TargetTitle)
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw "The test window did not open." }
    $edit = [E2E.Native]::FindWindowEx($hwnd, [IntPtr]::Zero, [NullString]::Value, [NullString]::Value)
    Start-Sleep -Milliseconds 300
    [pscustomobject]@{ Hwnd = $hwnd; Edit = $edit; PS = $ps; RS = $rs }
}

function Close-TestTarget($np) {
    [E2E.Native]::PostMessage($np.Hwnd, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null # WM_CLOSE
    for ($i = 0; $i -lt 30 -and [E2E.Native]::FindWindow([NullString]::Value, $TargetTitle) -ne [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100 }
    $np.PS.Dispose(); $np.RS.Dispose()
}

function Set-Foreground($np) {
    [E2E.Native]::ShowWindow($np.Hwnd, 9) | Out-Null # SW_RESTORE
    if ([E2E.Native]::GetForegroundWindow() -eq $np.Hwnd) { return $true }
    $fg = [E2E.Native]::GetForegroundWindow()
    $pidOut = 0
    $fgThread = [E2E.Native]::GetWindowThreadProcessId($fg, [ref]$pidOut)
    $me = [E2E.Native]::GetCurrentThreadId()
    [E2E.Native]::AttachThreadInput($me, $fgThread, $true) | Out-Null
    [E2E.Native]::BringWindowToTop($np.Hwnd) | Out-Null
    [E2E.Native]::SetForegroundWindow($np.Hwnd) | Out-Null
    [E2E.Native]::AttachThreadInput($me, $fgThread, $false) | Out-Null
    Start-Sleep -Milliseconds 200
    if ([E2E.Native]::GetForegroundWindow() -eq $np.Hwnd) { return $true }
    # The foreground lock refuses SetForegroundWindow from a background process. A real click in
    # the text box gets the focus; click only if that point shows the test text box.
    $r = New-Object E2E.Native+RECT
    [E2E.Native]::GetWindowRect($np.Edit, [ref]$r) | Out-Null
    $x = [int](($r.Left + $r.Right) / 2); $y = [int](($r.Top + $r.Bottom) / 2)
    $pt = New-Object E2E.Native+POINT; $pt.X = $x; $pt.Y = $y
    if ([E2E.Native]::WindowFromPoint($pt) -ne $np.Edit) { return $false }
    $old = New-Object E2E.Native+POINT; [E2E.Native]::GetCursorPos([ref]$old) | Out-Null
    [E2E.Native]::SetCursorPos($x, $y) | Out-Null
    [E2E.Native]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [E2E.Native]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 150
    [E2E.Native]::SetCursorPos($old.X, $old.Y) | Out-Null
    Start-Sleep -Milliseconds 150
    [E2E.Native]::GetForegroundWindow() -eq $np.Hwnd
}

function Get-TargetText($np) {
    $sb = New-Object System.Text.StringBuilder 65536
    [E2E.Native]::SendMessage($np.Edit, 0x0D, [IntPtr]65536, $sb) | Out-Null # WM_GETTEXT
    $sb.ToString()
}

function Clear-TargetText($np) {
    [E2E.Native]::SendMessage($np.Edit, 0x0C, [IntPtr]::Zero, "") | Out-Null # WM_SETTEXT
}

function Get-PadState {
    $pad = [E2E.Native]::FindWindow("LiveTyperScratchPad", [NullString]::Value)
    if ($pad -eq [IntPtr]::Zero) { return [pscustomobject]@{ Found = $false } }
    $r = New-Object E2E.Native+RECT
    [E2E.Native]::GetWindowRect($pad, [ref]$r) | Out-Null
    [pscustomobject]@{
        Found = $true; Visible = [E2E.Native]::IsWindowVisible($pad)
        Left = $r.Left; Top = $r.Top; Width = $r.Right - $r.Left; Height = $r.Bottom - $r.Top
    }
}

function Save-Screenshot([string]$path) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $g.Dispose(); $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
    $path
}

<#
  Holds the Talk Key for $HoldMs in the test window. $Actions is a hashtable of
  millisecond offset -> scriptblock (for example screenshots or Escape). Returns timings and
  foreground checks.
#>
function Invoke-TalkKey($np, [int]$HoldMs, [hashtable]$Actions = @{}) {
    if (-not (Set-Foreground $np)) { throw "The test window is not the foreground window: no keys injected." }
    $result = [ordered]@{ ForegroundLost = $false; LostTo = $null; ForegroundChecks = @(); PadStates = @(); Aborted = $false }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    foreach ($m in $script:Mods) { Key $m $false }; Key $VK_SPACE $false
    $pending = [System.Collections.Generic.SortedDictionary[int, scriptblock]]::new()
    foreach ($k in $Actions.Keys) { $pending[[int]$k] = $Actions[$k] }
    try {
        while ($sw.ElapsedMilliseconds -lt $HoldMs) {
            $fgOk = [E2E.Native]::GetForegroundWindow() -eq $np.Hwnd
            if (-not $fgOk) {
                $result.ForegroundLost = $true; $result.Aborted = $true; $result.LostTo = Get-WindowName ([E2E.Native]::GetForegroundWindow())
                Key $VK_ESCAPE $false; Key $VK_ESCAPE $true
                break
            }
            $due = @($pending.Keys | Where-Object { $_ -le $sw.ElapsedMilliseconds })
            foreach ($t in $due) {
                $result.ForegroundChecks += [pscustomobject]@{ AtMs = $sw.ElapsedMilliseconds; TargetForeground = $fgOk }
                $result.PadStates += Get-PadState
                & $pending[$t]
                $pending.Remove($t) | Out-Null
            }
            Start-Sleep -Milliseconds 20
        }
    } finally {
        Key $VK_SPACE $true; foreach ($m in $script:Mods) { Key $m $true }
    }
    $result.HeldMs = $sw.ElapsedMilliseconds
    [pscustomobject]$result
}

<# Waits for text in the test window. Also records each other window that had the focus meanwhile:
   the paste goes to the foreground window at paste time. #>
function Wait-ForPaste($np, [int]$TimeoutMs = 15000) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $elsewhere = @()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        $fg = [E2E.Native]::GetForegroundWindow()
        if ($fg -ne $np.Hwnd) {
            $name = "$($sw.ElapsedMilliseconds) ms: $(Get-WindowName $fg)"
            if (-not ($elsewhere | Where-Object { $_ -like "* ms: $(Get-WindowName $fg)" })) { $elsewhere += $name }
        }
        $t = Get-TargetText $np
        if ($t.Length -gt 0) {
            Start-Sleep -Milliseconds 500
            return [pscustomobject]@{ Text = (Get-TargetText $np); AfterReleaseMs = $sw.ElapsedMilliseconds; FocusElsewhere = $elsewhere }
        }
        Start-Sleep -Milliseconds 50
    }
    [pscustomobject]@{ Text = ""; AfterReleaseMs = $null; FocusElsewhere = $elsewhere }
}

function Format-NothingPasted($r) {
    if ($r.FocusElsewhere) { "nothing pasted; the focus went to $($r.FocusElsewhere -join ', ')" }
    else { "nothing pasted; the test window kept the focus" }
}

function Get-Words([string]$s) {
    @(($s.ToLowerInvariant() -replace "[^a-z0-9' ]", " ") -split "\s+" | Where-Object { $_ })
}

function Get-WordErrorRate([string]$expected, [string]$actual) {
    $r = Get-Words $expected; $h = Get-Words $actual
    $d = New-Object 'int[,]' ($r.Count + 1), ($h.Count + 1)
    for ($i = 0; $i -le $r.Count; $i++) { $d[$i, 0] = $i }
    for ($j = 0; $j -le $h.Count; $j++) { $d[0, $j] = $j }
    for ($i = 1; $i -le $r.Count; $i++) {
        for ($j = 1; $j -le $h.Count; $j++) {
            $c = if ($r[$i - 1] -eq $h[$j - 1]) { 0 } else { 1 }
            # Windows PowerShell 5.1 cannot parse a 2-D index with an expression inside a method call.
            $i1 = $i - 1; $j1 = $j - 1
            $del = $d[$i1, $j] + 1; $ins = $d[$i, $j1] + 1; $sub = $d[$i1, $j1] + $c
            $d[$i, $j] = [math]::Min([math]::Min($del, $ins), $sub)
        }
    }
    $errors = $d[$r.Count, $h.Count]
    [pscustomobject]@{ Errors = $errors; RefWords = $r.Count; WER = [math]::Round($errors / [math]::Max(1, $r.Count), 3) }
}

function Get-WavSeconds([string]$path) { ((Get-Item $path).Length - 44) / 32000.0 }

<# One full Dictation of the whole WAV: sentinel clipboard, hold, paste, checks. #>
function Test-Dictation([string]$wavPath, [string]$label, [int]$shots = 0, [int]$ExtraHoldMs = 1500) {
    $expected = (Get-Content ([IO.Path]::ChangeExtension($wavPath, ".txt")) -Raw).Trim()
    $holdMs = [int]((Get-WavSeconds $wavPath) * 1000) + $ExtraHoldMs
    Set-Clipboard $Sentinel
    $np = Start-TestTarget
    $from = Get-LogLineCount
    $actions = @{}
    for ($k = 1; $k -le $shots; $k++) {
        $at = [int]($holdMs * $k / ($shots + 1)); $file = Join-Path $OutDir "$label-shot$k.png"
        $actions[$at] = [scriptblock]::Create("Save-Screenshot '$file' | Out-Null")
    }
    try {
        $hold = Invoke-TalkKey $np $holdMs $actions
        $paste = Wait-ForPaste $np
        Start-Sleep -Seconds 2
        $clip = Get-Clipboard -Raw
        [pscustomobject]@{
            Case = $label; HeldMs = $hold.HeldMs; ForegroundLost = $hold.ForegroundLost; LostTo = $hold.LostTo
            ForegroundChecks = $hold.ForegroundChecks; PadStates = $hold.PadStates
            Pasted = $paste.Text; PasteSeenAfterReleaseMs = $paste.AfterReleaseMs; FocusElsewhere = $paste.FocusElsewhere
            Expected = $expected; WER = (Get-WordErrorRate $expected $paste.Text); ClipboardAfter = $clip
            ClipboardRestored = ($clip -eq $Sentinel); Memory = Get-AppMemory; Log = Get-LogSince $from; PadAfter = Get-PadState
        }
    } finally { Close-TestTarget $np }
}

function Test-ShortTap {
    Set-Clipboard $Sentinel
    $np = Start-TestTarget; $from = Get-LogLineCount
    try {
        $hold = Invoke-TalkKey $np 150
        Start-Sleep -Seconds 3
        [pscustomobject]@{ Case = "tap"; HeldMs = $hold.HeldMs; ForegroundLost = $hold.ForegroundLost; Pasted = (Get-TargetText $np); Pad = Get-PadState; Clipboard = (Get-Clipboard -Raw); Log = Get-LogSince $from }
    } finally { Close-TestTarget $np }
}

function Test-Escape {
    Set-Clipboard $Sentinel
    $np = Start-TestTarget; $from = Get-LogLineCount
    try {
        # The modifiers go up first while Space stays down: the Talk Key ends only when its main key
        # goes up. Then Escape cancels the Dictation.
        $hold = Invoke-TalkKey $np 4000 @{
            2500 = { foreach ($m in $script:Mods) { Key $m $true } }
            3000 = { Key $VK_ESCAPE $false; Start-Sleep -Milliseconds 60; Key $VK_ESCAPE $true }
        }
        Start-Sleep -Seconds 5
        [pscustomobject]@{ Case = "escape"; HeldMs = $hold.HeldMs; ForegroundLost = $hold.ForegroundLost; Pasted = (Get-TargetText $np); Pad = Get-PadState; Clipboard = (Get-Clipboard -Raw); Log = Get-LogSince $from }
    } finally { Close-TestTarget $np }
}

function Test-ImageClipboard([string]$wavPath) {
    $bmp = New-Object System.Drawing.Bitmap 32, 32
    $g = [System.Drawing.Graphics]::FromImage($bmp); $g.Clear([System.Drawing.Color]::Red); $g.Dispose()
    [System.Windows.Forms.Clipboard]::SetImage($bmp)
    $before = [System.Windows.Forms.Clipboard]::ContainsImage()
    $formatsBefore = [System.Windows.Forms.Clipboard]::GetDataObject().GetFormats()
    $np = Start-TestTarget; $from = Get-LogLineCount
    try {
        $holdMs = [int]((Get-WavSeconds $wavPath) * 1000) + 1500
        $hold = Invoke-TalkKey $np $holdMs
        $paste = Wait-ForPaste $np
        Start-Sleep -Seconds 2
        $after = [System.Windows.Forms.Clipboard]::ContainsImage()
        $img = [System.Windows.Forms.Clipboard]::GetImage()
        $pixel = if ($img) { $img.GetPixel(5, 5).Name } else { $null }
        [pscustomobject]@{
            Case = "image"; HeldMs = $hold.HeldMs; ForegroundLost = $hold.ForegroundLost; ContainsImageBefore = $before; ContainsImageAfter = $after
            PixelAfter = $pixel; ImageSizeAfter = $(if ($img) { "$($img.Width)x$($img.Height)" })
            FormatsBefore = $formatsBefore -join ", "; FormatsAfter = ([System.Windows.Forms.Clipboard]::GetDataObject().GetFormats() -join ", ")
            TextOnClipboard = [System.Windows.Forms.Clipboard]::ContainsText(); Pasted = $paste.Text; FocusElsewhere = $paste.FocusElsewhere; Log = Get-LogSince $from
        }
    } finally { Close-TestTarget $np }
}

<#
  Alt goes down just before the Talk Key goes up and stays down $AltAfterMs after the release.
  With $EscapeAtMs, Escape goes down that long after the release, while Alt is still down.
#>
function Test-AltHeld([string]$wavPath, [string]$label, [int]$AltAfterMs, [int]$EscapeAtMs = -1) {
    Set-Clipboard $Sentinel
    $np = Start-TestTarget; $from = Get-LogLineCount
    try {
        $holdMs = [int]((Get-WavSeconds $wavPath) * 1000) + 1500
        $hold = Invoke-TalkKey $np $holdMs @{ ($holdMs - 300) = { Key $VK_ALT $false } }
        $lost = $hold.ForegroundLost
        $sw = [Diagnostics.Stopwatch]::StartNew()
        try {
            $escSent = $false
            while ($sw.ElapsedMilliseconds -lt $AltAfterMs) {
                if ([E2E.Native]::GetForegroundWindow() -ne $np.Hwnd) { $lost = $true; break }
                if ($EscapeAtMs -ge 0 -and -not $escSent -and $sw.ElapsedMilliseconds -ge $EscapeAtMs) {
                    Key $VK_ESCAPE $false; Start-Sleep -Milliseconds 60; Key $VK_ESCAPE $true; $escSent = $true
                }
                Start-Sleep -Milliseconds 20
            }
            $textWhileHeld = Get-TargetText $np
        } finally {
            # A key between Alt down and Alt up keeps the window from opening its menu.
            Key $VK_F24 $false; Key $VK_F24 $true; Key $VK_ALT $true
        }
        $paste = Wait-ForPaste $np 6000
        Start-Sleep -Seconds 2
        $expected = (Get-Content ([IO.Path]::ChangeExtension($wavPath, ".txt")) -Raw).Trim()
        [pscustomobject]@{
            Case = $label; HeldMs = $hold.HeldMs; ForegroundLost = $lost; AltHeldAfterReleaseMs = $AltAfterMs
            EscapeAtMs = $EscapeAtMs; TextWhileAltHeld = $textWhileHeld; Pasted = $paste.Text; FocusElsewhere = $paste.FocusElsewhere
            WER = (Get-WordErrorRate $expected $paste.Text); Clipboard = (Get-Clipboard -Raw); Log = Get-LogSince $from
        }
    } finally { Close-TestTarget $np }
}

function Test-Case([string]$name, [scriptblock]$body) {
    try { & $body } catch { [pscustomobject]@{ Case = $name; Error = "$_" } }
}

<# Pass or fail for each case, with the reason. #>
function Get-Verdict($results) {
    function Add-Check($case, [bool]$pass, [string]$reason) {
        $script:verdictList += [pscustomobject]@{ Case = $case; Pass = $pass; Reason = $reason }
    }
    $script:verdictList = @()
    foreach ($name in $results.Keys) {
        $r = $results[$name]
        if ($null -eq $r) { continue }
        if ($r.PSObject.Properties.Name -contains "Error") { Add-Check $name $false "error: $($r.Error)"; continue }
        if ($r.PSObject.Properties.Name -contains "ForegroundLost" -and $r.ForegroundLost) { Add-Check $name $false "the focus moved away from the test window$(if ($r.LostTo) { " to $($r.LostTo)" })"; continue }
        switch ($name) {
            { $_ -in "dictation", "warm" } {
                if (-not $r.Pasted) { Add-Check $name $false (Format-NothingPasted $r); break }
                if ($r.WER.WER -gt $MaxWer) { Add-Check $name $false "WER $($r.WER.WER) > $MaxWer"; break }
                if (-not $r.ClipboardRestored) { Add-Check $name $false "clipboard not restored: '$($r.ClipboardAfter)'"; break }
                Add-Check $name $true "WER $($r.WER.WER), pasted $($r.PasteSeenAfterReleaseMs) ms after release"
            }
            { $_ -in "tap", "escape" } {
                if ($r.Pasted) { Add-Check $name $false "pasted '$($r.Pasted)'"; break }
                if ($r.Clipboard -ne $Sentinel) { Add-Check $name $false "clipboard changed: '$($r.Clipboard)'"; break }
                Add-Check $name $true "nothing pasted, clipboard kept"
            }
            "image" {
                if (-not $r.Pasted) { Add-Check $name $false (Format-NothingPasted $r); break }
                if (-not $r.ContainsImageAfter -or $r.PixelAfter -ne "ffff0000") { Add-Check $name $false "image not restored (pixel $($r.PixelAfter))"; break }
                Add-Check $name $true "pasted, image restored"
            }
            "alt-released" {
                if (-not $r.Pasted) { Add-Check $name $false "Alt went up: $(Format-NothingPasted $r)"; break }
                if ($r.WER.WER -gt $MaxWer) { Add-Check $name $false "WER $($r.WER.WER) > $MaxWer"; break }
                if ($r.Clipboard -ne $Sentinel) { Add-Check $name $false "clipboard not restored: '$($r.Clipboard)'"; break }
                Add-Check $name $true "waited for Alt, then pasted"
            }
            "alt-stuck" {
                if ($r.Pasted) { Add-Check $name $false "pasted with Alt down: '$($r.Pasted)'"; break }
                if (-not ($r.Log -match "paste: Some\(NotPasted\)")) { Add-Check $name $false "no NotPasted in the log"; break }
                if (-not $r.Clipboard -or $r.Clipboard -eq $Sentinel) { Add-Check $name $false "the text is not on the clipboard"; break }
                Add-Check $name $true "no keys sent, text left on the clipboard"
            }
            "alt-escape" {
                if ($r.Pasted) { Add-Check $name $false "pasted '$($r.Pasted)'"; break }
                if (-not ($r.Log -match "paste: Some\(Cancelled\)")) { Add-Check $name $false "no Cancelled in the log"; break }
                if ($r.Clipboard -ne $Sentinel) { Add-Check $name $false "clipboard not restored: '$($r.Clipboard)'"; break }
                Add-Check $name $true "cancelled, clipboard restored"
            }
            "quit" { Add-Check $name ([bool]$r.ExitedCleanly) $(if ($r.ExitedCleanly) { "exited" } else { "still running" }) }
        }
    }
    $script:verdictList
}

if ($NoRun) { return }

$results = [ordered]@{}
$from = Get-LogLineCount
Set-TalkKey $TalkKey
try {
    Start-App $Wav | Out-Null
    if ($Cases -contains "idle") { Start-Sleep -Seconds 3; $results.idle = Get-AppMemory } else { Start-Sleep -Seconds 2 }
    if ($Cases -contains "dictation") { $results.dictation = Test-Case "dictation" { Test-Dictation $Wav "cold" $Screenshots }; $results.loadedIdle = Get-AppMemory }
    if ($Cases -contains "warm") { $results.warm = Test-Case "warm" { Test-Dictation $Wav "warm" 0 } }
    if ($Cases -contains "tap") { $results.tap = Test-Case "tap" { Test-ShortTap } }
    if ($Cases -contains "escape") { $results.escape = Test-Case "escape" { Test-Escape } }
    if ($Cases -contains "image") { $results.image = Test-Case "image" { Test-ImageClipboard $Wav } }
    $alt = @("alt-released", "alt-stuck", "alt-escape") | Where-Object { $Cases -contains $_ }
    if ($alt) {
        # A short take: the Alt cases test the paste, not the speech.
        Stop-App | Out-Null; Start-App $ShortWav | Out-Null; Start-Sleep -Seconds 3
        Test-Case "alt-warmup" { Test-Dictation $ShortWav "alt-warmup" 0 } | Out-Null
        if ($alt -contains "alt-released") { $results["alt-released"] = Test-Case "alt-released" { Test-AltHeld $ShortWav "alt-released" 1200 } }
        if ($alt -contains "alt-stuck") { $results["alt-stuck"] = Test-Case "alt-stuck" { Test-AltHeld $ShortWav "alt-stuck" 7000 } }
        if ($alt -contains "alt-escape") { $results["alt-escape"] = Test-Case "alt-escape" { Test-AltHeld $ShortWav "alt-escape" 4000 1500 } }
    }
    if ($Cases -contains "quit") { $results.quit = Stop-App; Start-Sleep -Milliseconds 500; $results.quitLog = Get-LogSince $from | Select-Object -Last 3 }
} finally {
    if ($Cases -contains "quit") { Restore-Settings }
}
$results | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $OutDir "results.json") -Encoding utf8
$verdict = Get-Verdict $results
$verdict | ConvertTo-Json -Depth 3 | Set-Content (Join-Path $OutDir "verdict.json") -Encoding utf8
$verdict | Format-Table -AutoSize -Wrap | Out-String -Width 200
$failed = @($verdict | Where-Object { -not $_.Pass }).Count
"$(@($verdict).Count - $failed) passed, $failed failed. Results: $OutDir"
exit $(if ($failed) { 1 } else { 0 })
