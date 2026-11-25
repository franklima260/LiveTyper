<#
.SYNOPSIS
  Runs inside Windows Sandbox: the logon command that scripts\e2e-sandbox.ps1 writes.

.DESCRIPTION
  Points LiveTyper at the mapped models, runs scripts\e2e-test.ps1 against the mapped CPU-only
  build, copies the app log to the results folder, and writes done.json with the exit code. The
  launcher then closes the sandbox. It refuses to run outside that sandbox.
#>
param([string]$Cases = "")

$Results = "C:\results"
# Only the sandbox that scripts\e2e-sandbox.ps1 starts has these mapped folders.
$InSandbox = (Test-Path "C:\app\livetyper.exe") -and (Test-Path $Results) -and (Test-Path "C:\models")
if (-not $InSandbox) { throw "This script runs only inside the Windows Sandbox that scripts\e2e-sandbox.ps1 starts." }
$code = 2
Start-Transcript (Join-Path $Results "guest-transcript.txt") | Out-Null
try {
    $settingsDir = Join-Path $env:APPDATA "LiveTyper"
    New-Item -ItemType Directory -Force $settingsDir | Out-Null
    Set-Content (Join-Path $settingsDir "settings.toml") "models_dir = 'C:\models'" -Encoding ascii
    # Let the desktop finish its first logon before the test needs the foreground window. The
    # first-logon tasks open console windows (for example rgnupdt.exe) that take the focus. Keep a
    # test window in front until it holds the focus for 15 s in a row (at most 2 minutes).
    Set-Location C:\LiveTyper
    . C:\LiveTyper\scripts\e2e-test.ps1 -NoRun -Exe "C:\app\livetyper.exe" -OutDir $Results
    Start-Sleep -Seconds 5
    $np = Start-TestTarget
    try {
        $sw = [Diagnostics.Stopwatch]::StartNew(); $since = $null; $thieves = @()
        while ($sw.Elapsed.TotalSeconds -lt 120) {
            $fg = [E2E.Native]::GetForegroundWindow()
            if ($fg -eq $np.Hwnd) {
                if (-not $since) { $since = $sw.Elapsed.TotalSeconds }
                if ($sw.Elapsed.TotalSeconds - $since -ge 15) { break }
            } else {
                $name = Get-WindowName $fg
                if ($fg -ne [IntPtr]::Zero -and -not ($thieves -like "* s: $name")) { $thieves += "$([int]$sw.Elapsed.TotalSeconds) s: $name" }
                $since = $null
                Set-Foreground $np | Out-Null
            }
            Start-Sleep -Milliseconds 250
        }
        "desktop settled after $([int]$sw.Elapsed.TotalSeconds) s; focus taken by: $(if ($thieves) { $thieves -join '; ' } else { 'nothing' })"
    } finally { Close-TestTarget $np }
    $testArgs = @{ Exe = "C:\app\livetyper.exe"; OutDir = $Results }
    if ($Cases) { $testArgs.Cases = $Cases -split "," }
    & C:\LiveTyper\scripts\e2e-test.ps1 @testArgs
    $code = $LASTEXITCODE
} catch {
    "guest error: $_"
} finally {
    Copy-Item (Join-Path $env:LOCALAPPDATA "LiveTyper\livetyper.log") $Results -ErrorAction SilentlyContinue
    Stop-Transcript | Out-Null
    # The launcher closes the sandbox when it sees done.json.
    [pscustomobject]@{ ExitCode = $code } | ConvertTo-Json | Set-Content (Join-Path $Results "done.json") -Encoding utf8
}
