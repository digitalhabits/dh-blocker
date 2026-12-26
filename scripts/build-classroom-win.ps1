# Builds the Classroom installer for Windows, signed when the AZURE_* variables
# are set (see build-win.ps1 for the ordinary Blocker). x64 only: Windows on ARM
# runs it too, so teachers have one download to hand out.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

. (Join-Path $PSScriptRoot 'windows-signing-preflight.ps1')
if (-not (Test-ReddBlockWindowsSigning)) { exit 1 }
& (Join-Path $PSScriptRoot 'write-signing-config.ps1') -ProjectRoot $root

$target = 'x86_64-pc-windows-msvc'
node scripts/run-tauri.js build --target $target `
    --config src-tauri/tauri.classroom.conf.json `
    --config src-tauri/tauri.classroom.windows.conf.json `
    --config src-tauri/tauri.signing.generated.conf.json
if ($LASTEXITCODE -ne 0) { exit 1 }

$version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$cargoTarget = node -p "require('./scripts/build-env').getCargoTargetDir(process.env)"
$built = Join-Path $cargoTarget "$target\release\bundle\nsis\Digital Habits Classroom_${version}_x64-setup.exe"
New-Item -ItemType Directory -Force for-distribution | Out-Null
# The name the app's own update check looks for.
$out = "for-distribution\Digital-Habits-Classroom_${version}_x64-setup.exe"
Copy-Item $built $out -Force
Write-Host "Built: $out"
