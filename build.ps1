# Builds Vistazo into .\dist. Needs Rust; -Libraries also downloads mpv and PDFium.
param([switch]$Libraries)
$ErrorActionPreference = 'Stop'
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
if (-not (Test-Path $cargo)) { throw 'Rust was not found: https://rustup.rs' }

# Error messages inside the program do not carry the builder's own folders.
$registry = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$registry=cargo", "--remap-path-prefix=$PSScriptRoot=vistazo" -join [char]31
$dist = Join-Path $PSScriptRoot 'dist'
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
Push-Location $PSScriptRoot
try {
    & $cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Vistazo did not build.' }
}
finally { Pop-Location }
New-Item -ItemType Directory -Force $dist | Out-Null
Copy-Item (Join-Path $target 'release\vistazo.exe') $dist -Force
if ($Libraries) { & (Join-Path $PSScriptRoot 'get-libraries.ps1') -Destination $dist }
Write-Host "Ready: $dist\vistazo.exe"
