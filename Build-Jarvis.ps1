$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$cargoPath = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (!(Test-Path -LiteralPath $cargoPath)) { throw 'Install Rust from https://rust-lang.org/tools/install first.' }
& $cargoPath build --release --locked --manifest-path src-tauri/Cargo.toml
if ($LASTEXITCODE -ne 0) { throw 'Jarvis build failed.' }
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'src-tauri\target\release\jarvis-desktop.exe') -Destination (Join-Path $PSScriptRoot 'Jarvis.exe') -Force
Write-Output 'Ready: Jarvis.exe'
