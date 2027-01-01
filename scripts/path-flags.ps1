# Prints the cargo arguments that keep the folders of this PC out of the
# compiled files. rustc writes source paths into the panic messages, and those
# paths start with the home folder of whoever compiles.
#
#   $flags = & scripts\path-flags.ps1 -Target x86_64-pc-windows-msvc
#   cargo build --release @flags
#
# They go through --config, not RUSTFLAGS: cargo adds them to the rustflags of
# a .cargo/config.toml, and RUSTFLAGS would replace those.
param(
    [Parameter(Mandatory = $true)][string]$Target,
    # Other source folders compiled with the node, such as the phone engine.
    [string[]]$Source = @()
)

$ErrorActionPreference = "Stop"

$repo = Split-Path -Parent $PSScriptRoot
$sysroot = (& rustc --print sysroot | Out-String).Trim()
$commit = @(& rustc -vV) -match '^commit-hash: ' | ForEach-Object { $_ -replace '^commit-hash: ', '' }
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }

# When several prefixes match, rustc applies the last one: the general one goes first.
$map = @("$env:USERPROFILE=/home", "$repo=/zoka")
$map += $Source | ForEach-Object { "$_=/$(Split-Path -Leaf $_)" }
$map += "$cargoHome\registry\src=/cargo"
$map += "$sysroot\lib\rustlib\src\rust=/rustc/$commit"

"--config"
"target.$Target.rustflags=[" + (($map | ForEach-Object { "'--remap-path-prefix=$_'" }) -join ",") + "]"
