# Builds the WebAssembly of the web wallet or of the explorer's reader, without
# the folders of this PC inside it. Needs wasm-pack.
#
#   scripts\build-wasm.ps1 -Crate zoka-pq-wallet-wasm
#   scripts\build-wasm.ps1 -Crate zoka-pq-scan-wasm
#
# Then, in the repository of the site: npm run update-wasm -- <this repository>
param([Parameter(Mandatory = $true)][ValidateSet("zoka-pq-wallet-wasm", "zoka-pq-scan-wasm")][string]$Crate)

$ErrorActionPreference = "Stop"

$folder = Join-Path (Split-Path -Parent $PSScriptRoot) "crates\$Crate"
$flags = & (Join-Path $PSScriptRoot "path-flags.ps1") -Target wasm32-unknown-unknown

Push-Location $folder
try {
    wasm-pack build --release --target web --out-dir pkg --no-pack -- @flags
    if ($LASTEXITCODE -ne 0) { throw "wasm-pack failed (code $LASTEXITCODE)" }
} finally {
    Pop-Location
}
& (Join-Path $PSScriptRoot "check-local-paths.ps1") -Path (Join-Path $folder "pkg\$($Crate.Replace('-', '_'))_bg.wasm")
