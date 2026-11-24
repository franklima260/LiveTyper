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
$code = 2
Start-Transcript (Join-Path $Results "guest-transcript.txt") | Out-Null
try {
    if ($env:USERNAME -ne "WDAGUtilityAccount") { throw "This script runs only inside Windows Sandbox." }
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
    if ($env:USERNAME -eq "WDAGUtilityAccount") { shutdown.exe /s /t 3 }
}
