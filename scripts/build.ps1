# Builds DevSuite: devsuite.exe (desktop app), devsuite-web.exe (browser mode) and relay-server.exe.
#   powershell -ExecutionPolicy Bypass -File scripts\build.ps1 [-Debug] [-Package] [-TargetDir C:\build\devsuite]
# Drive D is nearly full on this machine, so -TargetDir (or $env:CARGO_TARGET_DIR) can put the
# build cache on another drive.
param([switch]$Debug, [switch]$Package, [string]$TargetDir)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
# No MSVC Build Tools here: the GNU toolchain (rust-toolchain.toml) needs gcc from WinLibs MinGW-w64.
$mingw = if ($env:MINGW_BIN) { $env:MINGW_BIN } else { "D:\rust\mingw64\bin" }
if (Test-Path "$mingw\gcc.exe") { $env:PATH = "$mingw;$env:PATH" }
# Company networks often block certificate revocation lookups; TLS certificates are still verified.
if (-not $env:CARGO_HTTP_CHECK_REVOKE) { $env:CARGO_HTTP_CHECK_REVOKE = "false" }
if ($TargetDir) { $env:CARGO_TARGET_DIR = $TargetDir }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
if (-not (Test-Path "web\public\vendor\monaco\vs\loader.js")) { & "$PSScriptRoot\vendor.ps1" }

$cargoArgs = @("build", "-p", "relay-server", "-p", "devsuite-server", "-p", "devsuite-desktop")
if (-not $Debug) { $cargoArgs += "--release" }
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$out = Join-Path $target ($(if ($Debug) { "debug" } else { "release" }))
Write-Host "Built: $out\devsuite.exe"

if ($Package) {
  $dist = Join-Path $root "dist\DevSuite"
  Remove-Item -Recurse -Force $dist -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force $dist | Out-Null
  Copy-Item "$out\devsuite.exe", "$out\devsuite-web.exe", "$out\relay-server.exe", "$out\WebView2Loader.dll" $dist
  Compress-Archive -Force -Path "$dist\*" -DestinationPath (Join-Path $root "dist\DevSuite.zip")
  Write-Host "Package: dist\DevSuite.zip"
}
