# Builds the Windows release binaries of the node, without the folders of this
# PC inside them.
#
#   scripts\build-release.ps1
param([string]$Features = "randomx,quantic-pq")

$ErrorActionPreference = "Stop"

$repo = Split-Path -Parent $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo "target" }
$flags = & (Join-Path $PSScriptRoot "path-flags.ps1") -Target x86_64-pc-windows-msvc

Push-Location $repo
try {
    cargo build --release --locked --features $Features --bins @flags
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (code $LASTEXITCODE)" }
} finally {
    Pop-Location
}
& (Join-Path $PSScriptRoot "check-local-paths.ps1") -Path (Join-Path $target "release\zoka.exe"), (Join-Path $target "release\zokahd.exe")
