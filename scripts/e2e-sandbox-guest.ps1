<#
.SYNOPSIS
  Runs inside Windows Sandbox: the logon command that scripts\e2e-sandbox.ps1 writes.

.DESCRIPTION
  Points LiveTyper at the mapped models, runs scripts\e2e-test.ps1 against the mapped CPU-only
  build, copies the app log to the results folder, writes done.json with the exit code, and shuts
  the sandbox down. Do not run it on your own desktop.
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
    # Let the desktop finish its logon before the test needs the foreground window.
    Start-Sleep -Seconds 10
    Set-Location C:\LiveTyper
    $testArgs = @{ Exe = "C:\app\livetyper.exe"; OutDir = $Results }
    if ($Cases) { $testArgs.Cases = $Cases -split "," }
    & C:\LiveTyper\scripts\e2e-test.ps1 @testArgs
    $code = $LASTEXITCODE
} catch {
    "guest error: $_"
} finally {
    Copy-Item (Join-Path $env:LOCALAPPDATA "LiveTyper\livetyper.log") $Results -ErrorAction SilentlyContinue
    Stop-Transcript | Out-Null
    [pscustomobject]@{ ExitCode = $code } | ConvertTo-Json | Set-Content (Join-Path $Results "done.json") -Encoding utf8
    shutdown.exe /s /t 3
}
