<#
.SYNOPSIS
  Runs the end-to-end test in Windows Sandbox, so that it does not use your keyboard, clipboard
  or windows.

.DESCRIPTION
  The script builds the CPU-only release (the sandbox has no Vulkan GPU) into target\e2e-cpu,
  stages it with the Visual C++ runtime DLLs, and starts a sandbox that maps:
    C:\LiveTyper  this checkout, read-only (scripts and tests\fixtures)
    C:\app        the staged build, read-only
    C:\models     your model folder, read-only
    C:\results    the run folder under target\e2e-sandbox, writable
  The sandbox has no network and no clipboard sharing with your desktop. In the sandbox,
  scripts\e2e-sandbox-guest.ps1 runs scripts\e2e-test.ps1 and writes the results. This script
  waits for them, closes the sandbox, prints the verdict, and exits with the test's exit code.

  Windows Sandbox must be on (Windows 11 Pro or Enterprise). In an elevated PowerShell:
      Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All
  then restart. Only one sandbox can run at a time.

  The sandbox window opens on your desktop. You can move it aside or minimize it (-Minimize) and
  keep working: the test's keys and clipboard stay inside the sandbox.

.EXAMPLE
  .\scripts\e2e-sandbox.ps1
.EXAMPLE
  .\scripts\e2e-sandbox.ps1 -NoBuild -Cases dictation,alt-escape,quit
#>
param(
    [switch]$NoBuild,
    [string[]]$Cases = @(),
    [int]$TimeoutMinutes = 20,
    [int]$MemoryMB = 8192,
    [string]$ModelsDir = (Join-Path $env:LOCALAPPDATA "LiveTyper\models"),
    [switch]$Minimize,
    # Build, stage and write the .wsb file, but do not start the sandbox.
    [switch]$PrepareOnly
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$Sandbox = Join-Path $env:windir "System32\WindowsSandbox.exe"
if (-not $PrepareOnly) {
    if (-not (Test-Path $Sandbox)) {
        throw "Windows Sandbox is not on. In an elevated PowerShell run: Enable-WindowsOptionalFeature -Online -FeatureName Containers-DisposableClientVM -All, then restart."
    }
    if (Get-Process WindowsSandbox* -ErrorAction SilentlyContinue) { throw "A Windows Sandbox is already running. Close it first: only one can run at a time." }
}
foreach ($f in "tts-15s.wav", "tts-15s.txt", "tts-05s.wav", "tts-05s.txt") {
    if (-not (Test-Path (Join-Path $Root "tests\fixtures\$f"))) { throw "tests\fixtures\$f is missing. Make the fixtures with scripts\make-test-audio.ps1." }
}
if (-not (Get-ChildItem $ModelsDir -Filter *.gguf -ErrorAction SilentlyContinue)) { throw "No models in $ModelsDir. Use -ModelsDir, or run scripts\download-models.ps1." }

$TargetDir = Join-Path $Root "target\e2e-cpu"
if (-not $NoBuild) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "cargo is not on PATH. Open a shell set up for README 'Build from source', or use -NoBuild." }
    Push-Location $Root
    # Windows PowerShell 5.1 turns cargo's progress on stderr into an error under "Stop".
    $ErrorActionPreference = "Continue"
    try {
        cargo build --release --locked --no-default-features --target-dir $TargetDir
        if ($LASTEXITCODE) { throw "The CPU-only build failed." }
    } finally { Pop-Location; $ErrorActionPreference = "Stop" }
}
$BuiltExe = Join-Path $TargetDir "release\livetyper.exe"
if (-not (Test-Path $BuiltExe)) { throw "$BuiltExe is missing. Run without -NoBuild." }

# The run folder: the staged app and the results.
$Run = Join-Path $Root ("target\e2e-sandbox\" + (Get-Date -Format "yyyyMMdd-HHmmss"))
$App = Join-Path $Run "app"; $Results = Join-Path $Run "results"
New-Item -ItemType Directory -Force $App, $Results | Out-Null
Copy-Item $BuiltExe $App

# The sandbox has no Visual C++ runtime. Copy the DLLs next to the app (app-local deployment).
$crt = "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"
$crtDir = $null
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path $vswhere) {
    $vs = & $vswhere -latest -products * -property installationPath
    if ($vs) {
        $crtDir = Get-ChildItem (Join-Path $vs "VC\Redist\MSVC") -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName "x64\Microsoft.VC143.CRT" } |
            Where-Object { Test-Path (Join-Path $_ "vcruntime140.dll") } | Select-Object -Last 1
    }
}
if (-not $crtDir) { $crtDir = Join-Path $env:windir "System32" }
foreach ($dll in $crt) {
    $src = Join-Path $crtDir $dll
    if (-not (Test-Path $src)) { throw "$dll not found in $crtDir. Install the Visual C++ Redistributable or Build Tools." }
    Copy-Item $src $App
}

function Format-Xml([string]$s) { [Security.SecurityElement]::Escape($s) }
<# The folder's real location. Inside a packaged (MSIX) app, such as a terminal in the Claude
   desktop app, %LOCALAPPDATA% can be redirected to the package's LocalCache. The sandbox service
   does not see that redirection and fails with 0x80070002. #>
function Resolve-HostFolder([string]$dir) {
    $item = Get-Item -LiteralPath $dir -Force
    $target = @($item.Target) | Where-Object { $_ } | Select-Object -First 1
    if ($target -and (Test-Path -LiteralPath $target)) { return (Get-Item -LiteralPath $target -Force).FullName }
    $item.FullName
}
function Get-Mapping([string]$hostDir, [string]$guestDir, [bool]$readOnly) {
    $real = Resolve-HostFolder $hostDir
    "    <MappedFolder><HostFolder>$(Format-Xml $real)</HostFolder><SandboxFolder>$guestDir</SandboxFolder><ReadOnly>$($readOnly.ToString().ToLower())</ReadOnly></MappedFolder>"
}
$caseArg = if ($Cases) { " -Cases " + ($Cases -join ",") } else { "" }
$wsb = @"
<Configuration>
  <VGpu>Disable</VGpu>
  <Networking>Disable</Networking>
  <AudioInput>Disable</AudioInput>
  <VideoInput>Disable</VideoInput>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <PrinterRedirection>Disable</PrinterRedirection>
  <MemoryInMB>$MemoryMB</MemoryInMB>
  <MappedFolders>
$(Get-Mapping $Root "C:\LiveTyper" $true)
$(Get-Mapping $App "C:\app" $true)
$(Get-Mapping $ModelsDir "C:\models" $true)
$(Get-Mapping $Results "C:\results" $false)
  </MappedFolders>
  <LogonCommand>
    <Command>powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\LiveTyper\scripts\e2e-sandbox-guest.ps1$(Format-Xml $caseArg)</Command>
  </LogonCommand>
</Configuration>
"@
$WsbFile = Join-Path $Run "e2e.wsb"
Set-Content $WsbFile $wsb -Encoding utf8
if ($PrepareOnly) { "Prepared $WsbFile. Start it with: WindowsSandbox.exe `"$WsbFile`""; exit 0 }

"Starting Windows Sandbox. Run folder: $Run"
Start-Process $Sandbox -ArgumentList "`"$WsbFile`""
$Done = Join-Path $Results "done.json"
$deadline = (Get-Date).AddMinutes($TimeoutMinutes)
$minimized = $false
while (-not (Test-Path $Done) -and (Get-Date) -lt $deadline) {
    Start-Sleep -Seconds 5
    if ($Minimize -and -not $minimized) {
        $w = Get-Process WindowsSandbox* -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
        if ($w) {
            if (-not ("E2ESandbox.Win" -as [type])) {
                Add-Type -Namespace E2ESandbox -Name Win -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);'
            }
            [E2ESandbox.Win]::ShowWindow($w.MainWindowHandle, 6) | Out-Null # SW_MINIMIZE
            $minimized = $true
        }
    }
}

if (-not (Test-Path $Done)) {
    Get-Process WindowsSandbox* -ErrorAction SilentlyContinue | Stop-Process -Force
    Write-Error "No result after $TimeoutMinutes minutes; the sandbox was closed. See $Results."
    exit 2
}
# Close the sandbox from here: a shutdown inside the guest makes the sandbox window show
# "The connection to the sandbox was lost". Wait until it is gone, so that the next run can start.
Get-Process WindowsSandbox* -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
for ($i = 0; $i -lt 30 -and (Get-Process WindowsSandbox*, vmmemSandbox -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Seconds 2 }

$exit = (Get-Content $Done -Raw | ConvertFrom-Json).ExitCode
$verdictFile = Join-Path $Results "verdict.json"
if (Test-Path $verdictFile) {
    Get-Content $verdictFile -Raw | ConvertFrom-Json | Format-Table Case, Pass, Reason -AutoSize -Wrap | Out-String -Width 200
} else {
    "No verdict. See $(Join-Path $Results 'guest-transcript.txt')."
}
"Exit code $exit. Results, screenshots and the app log: $Results"
exit $exit
