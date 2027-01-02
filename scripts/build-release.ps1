# Builds the Windows release binaries of the node, without the folders of this
# PC inside them.
#
#   scripts\build-release.ps1
param([string]$Features = "randomx,quantic-pq")

$ErrorActionPreference = "Stop"

$repo = Split-Path -Parent $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo "target" }
$flags = & (Join-Path $PSScriptRoot "path-flags.ps1") -Target x86_64-pc-windows-msvc

$cl = $env:CL
Push-Location $repo
try {
    # RandomX is C++: its asserts keep the full path of their source file, and
    # the flags of rustc do not reach them. cl.exe takes its own from CL.
    $env:CL = "/d1trimfile:`"$env:USERPROFILE\\`" $cl".Trim()
    cargo build --release --locked --features $Features --bins @flags
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (code $LASTEXITCODE)" }
} finally {
    $env:CL = $cl
    Pop-Location
}
& (Join-Path $PSScriptRoot "check-local-paths.ps1") -Path (Join-Path $target "release\zoka.exe"), (Join-Path $target "release\zokahd.exe")
