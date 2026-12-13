# Arma el minero CLI de Zoka Quantic para Windows:
# target\cli-miner\<versión>\zoka-cli-miner-<versión>-windows-x64.zip (testnet)
# target\cli-miner\<versión>\zoka-cli-miner-mainnet-<versión>-windows-x64.zip
#
# Los dos llevan el mismo script. El de la mainnet suma un archivo "network"
# que dice "mainnet" (el script lee de ahí la red, la carpeta y los puertos) y
# su propia guía, de packaging\cli-miner\mainnet. Si el código todavía no fija
# el génesis de la mainnet, el kit solo sirve para un ensayo: lo avisa.
#
# Cada pieza se verifica antes de entrar, como en prepare-release.ps1 de ZSilent:
# zoka.exe tiene que ser la versión de Cargo.toml, traer el nodo y la wallet v2
# (feature quantic-pq) y sus datos de versión de Windows. Adentro va un
# SHA256SUMS.txt de todos los archivos, y al lado del zip, el hash del zip. Tor
# ya no va: la v2 llega a la red por iroh. XMRig tampoco: cada uno lo baja de su
# release oficial. No publica nada.
#
# Uso: .\scripts\build-cli-miner.ps1 [-Network testnet|mainnet]

[CmdletBinding()]
param(
    [ValidateSet("testnet", "mainnet")]
    [string]$Network = "testnet"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$repo = Split-Path -Parent $PSScriptRoot
$source = Join-Path $repo "packaging\cli-miner"
if ($Network -eq "mainnet") {
    $docs = Join-Path $source "mainnet"
    $dataName = "quantic-mainnet"
    $name = "zoka-cli-miner-mainnet-{0}-windows-x64"
} else {
    $docs = $source
    $dataName = "quantic-testnet-v3"
    $name = "zoka-cli-miner-{0}-windows-x64"
}

$version = [regex]::Match((Get-Content -LiteralPath (Join-Path $repo "Cargo.toml") -Raw), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw "Could not read the version from Cargo.toml" }

# El nodo.
$zoka = Join-Path $repo "target\release\zoka.exe"
if (-not (Test-Path -LiteralPath $zoka)) { throw "Missing $zoka. Build it with: cargo build --release --features randomx,quantic-pq --bins" }
$reported = (& $zoka --version 2>&1 | Out-String).Trim()
if ($reported -ne "zoka $version") { throw "zoka.exe says '$reported', the source is $version. Rebuild it." }
$info = (Get-Item -LiteralPath $zoka).VersionInfo
if ($info.ProductName -ne "Zoka" -or $info.ProductVersion -ne $version) {
    throw "zoka.exe has no Windows version data (product '$($info.ProductName)', version '$($info.ProductVersion)'). Rebuild it with the Windows SDK (rc.exe)."
}
$probe = Join-Path ([System.IO.Path]::GetTempPath()) ("zoka-cli-probe-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $probe | Out-Null
$previousHome = $env:ZOKA_HOME
$env:ZOKA_HOME = $probe
try {
    $list = (& $zoka quantic-pq-wallet list --network $Network --dir (Join-Path $probe $dataName) --json 2>&1 | Out-String)
    $listExit = $LASTEXITCODE
} finally {
    $env:ZOKA_HOME = $previousHome
}
if ($listExit -ne 0 -or $list -notmatch '"wallets"') { throw "zoka.exe was built without the Zoka Quantic v2 wallet. Rebuild with: cargo build --release --features randomx,quantic-pq --bins" }

if ($Network -eq "mainnet" -and (Get-Content -LiteralPath (Join-Path $repo "src\economics.rs") -Raw) -match 'QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = None;') {
    Write-Warning "The source fixes no mainnet genesis yet: this kit only serves a rehearsal (ZOKA_PRE_GENESIS=yes). The one users get is built on launch day."
}

# Armado.
$name = $name -f $version
$outRoot = Join-Path $repo "target\cli-miner\$version"
$pkg = Join-Path $outRoot $name
if (Test-Path -LiteralPath $pkg) { throw "$pkg already exists. Move it away first; this script does not delete anything." }
New-Item -ItemType Directory -Force -Path $pkg | Out-Null
Copy-Item -LiteralPath $zoka -Destination $pkg
Copy-Item -LiteralPath (Join-Path $source "windows\zoka-miner.ps1") -Destination $pkg
Get-ChildItem -LiteralPath (Join-Path $source "windows") -Filter "*.cmd" | Copy-Item -Destination $pkg
Copy-Item -LiteralPath (Join-Path $docs "README.md") -Destination $pkg
Copy-Item -LiteralPath (Join-Path $docs "LEEME.md") -Destination $pkg
if ($Network -eq "mainnet") {
    [System.IO.File]::WriteAllText((Join-Path $pkg "network"), "mainnet`n")
}

# Los hashes de adentro, con rutas relativas y barras normales (como sha256sum).
$lines = Get-ChildItem -LiteralPath $pkg -Recurse -File | Sort-Object FullName | ForEach-Object {
    $rel = $_.FullName.Substring($pkg.Length + 1) -replace '\\', '/'
    "{0}  {1}" -f (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(), $rel
}
[System.IO.File]::WriteAllLines((Join-Path $pkg "SHA256SUMS.txt"), [string[]]$lines)

$zip = Join-Path $outRoot "$name.zip"
if (Test-Path -LiteralPath $zip) { throw "$zip already exists." }
# A mano y no con Compress-Archive: el de Windows PowerShell 5.1 guarda las rutas
# con barras invertidas, fuera del formato zip, y otros programas lo extraen mal.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    Get-ChildItem -LiteralPath $pkg -Recurse -File | Sort-Object FullName | ForEach-Object {
        $entry = "$name/" + ($_.FullName.Substring($pkg.Length + 1) -replace '\\', '/')
        [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $_.FullName, $entry, [System.IO.Compression.CompressionLevel]::Optimal)
    }
} finally {
    $archive.Dispose()
}
$zipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
# Con LF y no con Add-Content (CRLF): build-cli-miner-linux.sh suma su línea al
# mismo archivo, y sha256sum -c no lee una línea con CR.
[System.IO.File]::AppendAllText((Join-Path $outRoot "SHA256SUMS.txt"), ("{0}  {1}.zip`n" -f $zipHash, $name))

Write-Host "Prepared (not published): $zip"
Write-Host "SHA-256: $zipHash"
