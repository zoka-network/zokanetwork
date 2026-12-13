# Minero de Zoka Quantic por línea de comandos, para Windows. El mismo script
# va en el kit de la testnet y en el de la mainnet: la red sale del archivo
# "network" que build-cli-miner.ps1 -Network mainnet deja al lado. Sin ese
# archivo es la testnet, como siempre.
#
# Todo queda dentro de la carpeta del paquete, en .\data\quantic-testnet-v3
# (.\data\quantic-mainnet en la mainnet), con el mismo orden que ZSilent:
# node (la cadena y la identidad del nodo), wallets y wallet-mirror (la copia
# de la cadena que leen las wallets). El nodo llega a la red por los relays de
# Zoka y de n0, sin abrir puertos. Su API va en 127.0.0.1:9180 (9280 en la
# mainnet), así que puede convivir con ZSilent (9140 y 9240); el Stratum para
# XMRig, en 127.0.0.1:3333 (3334 en la mainnet), el mismo puerto que el
# Stratum de ZSilent de esa red (-StratumPort lo cambia). No tiene sentido
# minar con los dos a la vez: se reparten la CPU.
#
# El nodo no mina solo: mina XMRig a través de su Stratum. Si
# XMRig está al lado de este script, "mine" lo arranca. "get-xmrig" lo baja de
# sus releases oficiales y controla el SHA-256 publicado. Si Windows Defender
# lo borra o lo frena, los dos lo explican, abren Seguridad de Windows y
# siguen solos cuando el usuario lo permite: el script nunca cambia Defender.
#
# "mine" queda vigilado: si XMRig se cierra vuelve a los 10 s, y si se cae el
# nodo se rearman los dos. "autostart" lo hace arrancar al iniciar sesión.
#
# Uso: zoka-miner.ps1 <create-wallet | restore-wallet | get-xmrig | address | view-key | mine | autostart [-Off] | balance | status | node-id> [-Wallet nombre] [-Threads n] [-StratumPort n] [-Xmrig ruta]

param(
    [Parameter(Position = 0)]
    [ValidateSet("create-wallet", "restore-wallet", "get-xmrig", "address", "view-key", "mine", "autostart", "balance", "status", "node-id", "help")]
    [string]$Command = "help",
    [string]$Wallet = "miner",
    [int]$Threads = 0,
    # 0: el de la red (3333 en la testnet, 3334 en la mainnet).
    [int]$StratumPort = 0,
    [string]$Xmrig = "",
    # Modo Tor (opcional): el SOCKS de un Tor que ya corre, 127.0.0.1:9150 el
    # de Tor Browser o 127.0.0.1:9050 el de tor.exe.
    [string]$Tor = "",
    # Con "autostart": deja de arrancar con Windows.
    [switch]$Off
)

$ErrorActionPreference = "Stop"
# Si el usuario eligió el puerto del Stratum, se respeta aunque esté ocupado.
$StratumPortGiven = $PSBoundParameters.ContainsKey("StratumPort")
$Root = $PSScriptRoot
$Zoka = Join-Path $Root "zoka.exe"
$Network = "testnet"
$NetworkFile = Join-Path $Root "network"
if ((Test-Path -LiteralPath $NetworkFile) -and ((Get-Content -LiteralPath $NetworkFile -Raw).Trim() -eq "mainnet")) {
    $Network = "mainnet"
}
if ($Network -eq "mainnet") {
    $Title = "Zoka Quantic Mainnet CLI miner"
    $Data = Join-Path $Root "data\quantic-mainnet"
    $ApiBind = "127.0.0.1:9280"
    $DefaultStratumPort = 3334
    $ViewKeyPage = "the explorer's My wallet page (zoka.network links to it)"
    $AutostartName = "Zoka Mainnet CLI miner"
} else {
    $Title = "Zoka Quantic Testnet v3 CLI miner"
    $Data = Join-Path $Root "data\quantic-testnet-v3"
    $ApiBind = "127.0.0.1:9180"
    $DefaultStratumPort = 3333
    $ViewKeyPage = "https://zokascan.cc/wallet"
    $AutostartName = "Zoka CLI miner"
    # La testnet v3 es una cadena nueva: el nodo empieza de cero, y las wallets de
    # la v2 (las mismas frases, las mismas direcciones) pasan una sola vez.
    $Old = Join-Path $Root "data\quantic-testnet-v2"
    $Marker = Join-Path $Data "migrated-from-v2"
    if ((Test-Path -LiteralPath (Join-Path $Old "wallets")) -and -not (Test-Path -LiteralPath $Marker)) {
        New-Item -ItemType Directory -Force -Path (Join-Path $Data "wallets") | Out-Null
        Get-ChildItem -LiteralPath (Join-Path $Old "wallets") -File | ForEach-Object {
            $to = Join-Path (Join-Path $Data "wallets") $_.Name
            if (-not (Test-Path -LiteralPath $to)) { Copy-Item -LiteralPath $_.FullName -Destination $to }
        }
        New-Item -ItemType File -Path $Marker | Out-Null
    }
}
if (-not $StratumPortGiven) { $StratumPort = $DefaultStratumPort }
$NodeDir = Join-Path $Data "node"
$Descriptor = Join-Path $NodeDir "peer.json"
$Api = "http://$ApiBind"
$Stratum = "127.0.0.1:$StratumPort"
$NodeLog = Join-Path $Data "node.log"
$NodeErrLog = Join-Path $Data "node-errors.log"

New-Item -ItemType Directory -Force -Path $NodeDir | Out-Null

function Say([string]$Text, [string]$Color = "Gray") { Write-Host $Text -ForegroundColor $Color }

function Read-Password([string]$Prompt) {
    $secure = Read-Host -Prompt $Prompt -AsSecureString
    $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try { return [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) }
    finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
}

# La contraseña viaja a zoka.exe por una variable de entorno de este proceso:
# nunca como argumento (la vería cualquiera que liste los procesos) ni en pantalla.
function Invoke-WithPassword([string]$Password, [scriptblock]$Action) {
    $env:ZOKA_CLI_PASSWORD = $Password
    try { & $Action } finally { Remove-Item Env:ZOKA_CLI_PASSWORD -ErrorAction SilentlyContinue }
}

function Test-WalletExists { return (Test-Path -LiteralPath (Join-Path $Data "wallets\$Wallet.json")) }

function Get-Address([switch]$Full) {
    $extra = @()
    if ($Full) { $extra = @("--full") }
    $out = & $Zoka quantic-pq-wallet address --network $Network --dir $Data --name $Wallet @extra 2>&1
    if ($LASTEXITCODE -ne 0) { throw "Could not read the address of wallet '$Wallet': $out" }
    return ("" + $out).Trim()
}

function Test-NodeOnline {
    try { Invoke-RestMethod -Uri "$Api/status" -TimeoutSec 3 | Out-Null; return $true } catch { return $false }
}

# La identidad del nodo se cifra con 32 bytes al azar que se crean la primera
# vez, como en ZSilent 4.0. Nunca se muestran.
function Get-NodeSecret {
    $file = Join-Path $NodeDir "node.identity.secret"
    if (-not (Test-Path -LiteralPath $file)) {
        $bytes = New-Object byte[] 32
        [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
        [System.IO.File]::WriteAllText($file, (($bytes | ForEach-Object { $_.ToString("x2") }) -join ""))
    }
    $secret = [System.IO.File]::ReadAllText($file).Trim()
    if ($secret.Length -eq 0) { throw "$file is empty" }
    return $secret
}

# XMRig no viene en el paquete: -Xmrig, o xmrig.exe al lado de este script (suelto
# o en la carpeta del zip oficial, xmrig-<versión>), o en el PATH.
function Find-Xmrig {
    if ($Xmrig) {
        if (-not (Test-Path -LiteralPath $Xmrig -PathType Leaf)) { throw "XMRig not found at $Xmrig" }
        return (Resolve-Path -LiteralPath $Xmrig).Path
    }
    $here = Join-Path $Root "xmrig.exe"
    if (Test-Path -LiteralPath $here -PathType Leaf) { return $here }
    $nested = Get-ChildItem -LiteralPath $Root -Directory -Filter "xmrig*" -ErrorAction SilentlyContinue |
        ForEach-Object { Join-Path $_.FullName "xmrig.exe" } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if ($nested) { return $nested }
    $onPath = Get-Command xmrig.exe -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($onPath) { return $onPath.Source }
    return $null
}

# XMRig 6.25.0, la versión con la que se prueba Zoka. El hash es el del
# SHA256SUMS de github.com/xmrig/xmrig/releases/tag/v6.25.0. Del zip sale solo
# xmrig.exe: el driver WinRing0x64.sys que trae también lo frena el antivirus,
# y XMRig mina sin él.
$XmrigVersion = "6.25.0"
$XmrigArchive = "xmrig-$XmrigVersion-windows-gcc-x64.zip"
$XmrigSha256 = "3d4b59dafc50900414aa93cdba7cd7f929137ee58e3e8285f7db1c05d1ac327c"
$XmrigUrl = "https://github.com/xmrig/xmrig/releases/download/v$XmrigVersion/$XmrigArchive"

$XmrigFolder = Join-Path $Root "xmrig-$XmrigVersion"
# El zip verificado queda al lado de xmrig.exe: si el antivirus lo borra, se
# vuelve a sacar de ahí (otra vez controlado) sin bajarlo de nuevo.
$XmrigKept = Join-Path $XmrigFolder $XmrigArchive

function Say-AntivirusHelp {
    Say "Your antivirus removed or stopped xmrig.exe: antivirus programs flag CPU miners as threats." "Yellow"
    Say "To allow only XMRig: Windows Security > Virus & threat protection > Protection history," "Yellow"
    Say "open the XMRig entry, check that its file is in this folder and choose Actions > Allow on device." "Yellow"
    Say "Then run 2-get-xmrig.cmd again. README.md, step 3, explains it and how to undo it." "Yellow"
}

# Windows Defender trata a XMRig como troyano: lo borra al escribirlo o lo
# frena al arrancar. Nada de este script cambia Defender (un permiso así vale
# para toda la PC, y Microsoft marca a los programas que lo hacen): solo lee
# qué detectó, abre Seguridad de Windows y espera a que el usuario lo permita.

# La última detección de XMRig desde $Since: por el archivo xmrig.exe, o por
# el proceso que se frenó. $null si no hay o si Defender no se puede leer
# (otro antivirus, o Defender apagado).
function Get-AntivirusDetection([datetime]$Since, [int]$ProcessId = 0) {
    try {
        $all = @(Get-MpThreatDetection -ErrorAction Stop)
    } catch {
        return $null
    }
    $hit = $all | Where-Object {
        $when = @($_.InitialDetectionTime, $_.LastThreatStatusChangeTime) | Where-Object { $_ } | Sort-Object | Select-Object -Last 1
        $resources = @($_.Resources) -join "`n"
        $when -ge $Since.AddSeconds(-5) -and
            ($resources -match '(?i)\\xmrig\.exe' -or ($ProcessId -gt 0 -and $resources -match "process:_pid:$ProcessId,"))
    } | Sort-Object InitialDetectionTime | Select-Object -Last 1
    if (-not $hit) { return $null }
    $name = ""
    try {
        $name = (Get-MpThreat -ErrorAction Stop | Where-Object { $_.ThreatID -eq $hit.ThreatID } | Select-Object -First 1).ThreatName
    } catch { }
    return [pscustomobject]@{ ThreatId = [int64]$hit.ThreatID; Name = $name }
}

# Si el usuario ya permitió esa detección (Permitir en el dispositivo):
# acción 6 en la lista de Defender. Solo lee.
function Test-AntivirusAllows([int64]$ThreatId) {
    try {
        $preferences = Get-MpPreference -ErrorAction Stop
    } catch {
        return $false
    }
    $ids = @($preferences.ThreatIDDefaultAction_Ids)
    $actions = @($preferences.ThreatIDDefaultAction_Actions)
    for ($i = 0; $i -lt $ids.Count; $i++) {
        if ([int64]$ids[$i] -eq $ThreatId -and $i -lt $actions.Count -and [int]$actions[$i] -eq 6) { return $true }
    }
    return $false
}

# Explica, abre Seguridad de Windows en el historial de protección y espera a
# que el usuario permita la detección. Enter vuelve a probar en el acto (por si
# la lista de Defender no se puede leer); Ctrl+C corta todo.
function Wait-AntivirusAllow($Detection, [string]$Exe) {
    Say ""
    $what = if ($Detection.Name) { " ($($Detection.Name))" } else { "" }
    Say "Windows Defender stopped XMRig$what. It treats every CPU miner as a threat." "Yellow"
    if ($Exe -and $Exe.StartsWith($XmrigFolder, [StringComparison]::OrdinalIgnoreCase)) {
        Say "This XMRig is the official $XmrigVersion, checked against its published SHA-256. To mine, allow it:" "Yellow"
    } else {
        Say "Allow it only if you trust this copy ($Exe). To mine with it:" "Yellow"
    }
    Say "  1. Windows Security opens on Protection history: open the XMRig entry" "Yellow"
    Say "     (Windows may ask for administrator permission to show it)." "Yellow"
    Say "  2. Actions > Allow on device (or Allow). If it only offers Restore, restore it," "Yellow"
    Say "     then choose Allow on device in the new entry that appears." "Yellow"
    Say "Nothing in this package changes your antivirus. To undo it later:" "Yellow"
    Say "Virus & threat protection > Allowed threats > Don't allow." "Yellow"
    try { Start-Process "windowsdefender://history" } catch { }
    Say "Waiting for your permission. Press Enter to try again now, or Ctrl+C to stop." "Cyan"
    while ($true) {
        if ($Detection.ThreatId -and (Test-AntivirusAllows $Detection.ThreatId)) {
            Say "Allowed. Carrying on." "Green"
            return
        }
        try {
            while ([Console]::KeyAvailable) {
                if ([Console]::ReadKey($true).Key -eq [ConsoleKey]::Enter) { Say "Trying again." "Cyan"; return }
            }
        } catch { }
        Start-Sleep -Seconds 3
    }
}

# Saca xmrig.exe del zip verificado (el hash se controla de nuevo). $true si
# sigue ahí 3 s después: el antivirus a veces lo borra un momento más tarde.
function Expand-Xmrig([string]$Archive, [string]$Exe) {
    $sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $Archive).Hash.ToLower()
    if ($sha -ne $XmrigSha256) {
        Remove-Item -LiteralPath $Archive -Force
        throw "$Archive no longer matches XMRig's official SHA-256 (got $sha). It was deleted: run 2-get-xmrig.cmd again."
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        $entry = $zip.Entries | Where-Object { $_.FullName -match '(^|/)xmrig\.exe$' } | Select-Object -First 1
        if (-not $entry) { throw "xmrig.exe is not inside $XmrigArchive" }
        try {
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $Exe, $true)
        } catch {
            return $false
        }
    } finally {
        $zip.Dispose()
    }
    Start-Sleep -Seconds 3
    return (Test-Path -LiteralPath $Exe -PathType Leaf)
}

function Get-Xmrig {
    $found = Find-Xmrig
    if ($found) {
        Say "XMRig is already here: $found" "Green"
        return
    }
    New-Item -ItemType Directory -Force -Path $XmrigFolder | Out-Null
    $exe = Join-Path $XmrigFolder "xmrig.exe"
    $kept = (Test-Path -LiteralPath $XmrigKept -PathType Leaf) -and
        ((Get-FileHash -Algorithm SHA256 -LiteralPath $XmrigKept).Hash.ToLower() -eq $XmrigSha256)
    if ($kept) {
        Say "Using the XMRig $XmrigVersion download that is already here (its SHA-256 matches)." "Cyan"
    } else {
        Say "Downloading XMRig $XmrigVersion from its official releases:" "Cyan"
        Say "  $XmrigUrl"
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $progress = $ProgressPreference
        $ProgressPreference = "SilentlyContinue"
        try {
            Invoke-WebRequest -Uri $XmrigUrl -OutFile $XmrigKept -UseBasicParsing
        } finally {
            $ProgressPreference = $progress
        }
        $sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $XmrigKept).Hash.ToLower()
        if ($sha -ne $XmrigSha256) {
            Remove-Item -LiteralPath $XmrigKept -Force
            throw "The download does not match XMRig's official SHA-256 (got $sha, expected $XmrigSha256). It was deleted and nothing was unpacked."
        }
        Say "SHA-256 matches the official one: $sha" "Green"
    }
    $since = Get-Date
    if (-not (Expand-Xmrig $XmrigKept $exe)) {
        $detection = Get-AntivirusDetection -Since $since
        if (-not $detection) {
            Say-AntivirusHelp
            return
        }
        Wait-AntivirusAllow $detection $exe
        if (-not (Expand-Xmrig $XmrigKept $exe)) {
            Say "The antivirus still removes xmrig.exe." "Yellow"
            Say-AntivirusHelp
            return
        }
    }
    Say "XMRig $XmrigVersion is ready in $XmrigFolder" "Green"
    Say "Next: 3-start-mining.cmd" "Cyan"
}

# Start-Process junta los argumentos con espacios: los que tienen espacios van
# entre comillas (la carpeta del paquete puede tenerlos).
function Join-Arguments([string[]]$Values) {
    return ($Values | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join " "
}

function Start-NodeProcess([string]$address) {
    # El nodo nunca pisa un archivo: el descriptor de la corrida anterior se borra.
    if (Test-Path -LiteralPath $Descriptor) { Remove-Item -LiteralPath $Descriptor }
    $argv = @("quantic-pq-node", "serve", "--network", $Network,
        "--db", (Join-Path $NodeDir "db"), "--identity", (Join-Path $NodeDir "node.identity"),
        "--api", $ApiBind, "--descriptor-out", $Descriptor, "--stratum", $Stratum, "--mine-to", $address)
    if ($Tor) { $argv += @("--tor", $Tor) }
    $env:ZOKA_PQ_PASSWORD = Get-NodeSecret
    try {
        return Start-Process -FilePath $Zoka -ArgumentList (Join-Arguments $argv) -NoNewWindow -PassThru `
            -RedirectStandardOutput $NodeLog -RedirectStandardError $NodeErrLog
    } finally {
        Remove-Item Env:ZOKA_PQ_PASSWORD -ErrorAction SilentlyContinue
    }
}

function Stop-NodeProcess($node) {
    # Ctrl+C también le llega al nodo, que cierra su base solo; si no termina, se corta.
    if ($node -and -not $node.HasExited -and -not $node.WaitForExit(15000)) {
        Stop-Process -Id $node.Id -Force -ErrorAction SilentlyContinue
    }
}

function Test-PortInUse([int]$Port) {
    return [bool](Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
}

# El puerto del Stratum. Si otro programa (el Stratum de ZSilent, por ejemplo)
# ya escucha en él en cualquier dirección, Windows igual deja abrirlo en
# 127.0.0.1, y XMRig termina en uno o en otro según la dirección. Sin
# -StratumPort se toma el siguiente libre y se avisa; con -StratumPort, error.
function Select-StratumPort {
    if (-not (Test-PortInUse $StratumPort)) { return }
    if ($StratumPortGiven) {
        throw "Port $StratumPort is already in use by another program. Close it, or choose another port with -StratumPort."
    }
    $free = ($StratumPort + 1)..($StratumPort + 10) | Where-Object { -not (Test-PortInUse $_) } | Select-Object -First 1
    if (-not $free) { throw "Ports $StratumPort to $($StratumPort + 10) are in use. Choose a free one with -StratumPort." }
    Say "Port $StratumPort is already in use (ZSilent's Stratum, for example), so this miner's Stratum uses $free." "Yellow"
    Say "Mining with ZSilent and with this miner at the same time splits the same CPU." "Yellow"
    $script:StratumPort = $free
    $script:Stratum = "127.0.0.1:$free"
}

# XMRig recién cuando el nodo está al día con la red: antes minaría sobre una
# punta vieja, y ese trabajo se tira. La misma regla que usa el Stratum del
# nodo: algún par en sesión, la altura de la red conocida y a 2 bloques o menos.
# Muestra cuánto falta en una sola línea. $false si el nodo se cayó.
function Wait-NodeInStep($node) {
    $shown = $false
    while (-not $node.HasExited) {
        $s = $null
        try { $s = Invoke-RestMethod -Uri "$Api/status" -TimeoutSec 5 } catch { }
        if ($s) {
            $height = [int64]$s.height
            $best = [int64]$s.peers.best_height
            $outbound = [int]$s.peers.outbound
            $inbound = [int]$s.peers.inbound
            $inStep = ($outbound -eq 0 -and $inbound -gt 0) -or
                ($outbound -gt 0 -and $best -gt 0 -and $height + 2 -ge $best)
            if ($inStep) {
                if ($shown) { Write-Host "" }
                return $true
            }
            $text = if ($best -gt 0) {
                "Downloading the chain: block {0:N0} of {1:N0}" -f $height, $best
            } else {
                "Joining the network..."
            }
            Write-Host ("`r" + $text.PadRight(60)) -NoNewline -ForegroundColor Gray
            $shown = $true
        }
        Start-Sleep -Seconds 2
    }
    if ($shown) { Write-Host "" }
    return $false
}

# Mina vigilado: si XMRig se cierra, vuelve a los 10 s; si se cae el nodo, se
# rearman los dos a los 15 s. Solo Ctrl+C (o cerrar la ventana) lo para.
function Start-Mining {
    if (-not (Test-WalletExists)) {
        throw "There is no wallet '$Wallet' yet. Run 1-create-wallet.cmd (or restore-wallet.cmd) first."
    }
    if (Test-NodeOnline) { throw "A node is already running on $Api. Close it first." }
    Select-StratumPort
    $address = Get-Address -Full
    $short = Get-Address
    $cores = [Environment]::ProcessorCount
    if ($Threads -le 0) { $Threads = [Math]::Max(1, $cores - 1) }
    $miner = Find-Xmrig
    if ($Tor) { Say "Tor mode: the node connects only through Tor at $Tor, to the network's onion seeds." "Cyan" }

    $round = 0
    $xmrigProcess = $null
    while ($true) {
        $round++
        $node = Start-NodeProcess $address
        try {
            Say "Starting the node and joining the network..."
            $deadline = (Get-Date).AddMinutes(3)
            $online = $false
            while (-not $online) {
                $online = Test-NodeOnline
                if ($online) { break }
                if ($node.HasExited -or (Get-Date) -gt $deadline) {
                    # La primera vez es un error para ver; después, se reintenta solo.
                    if ($round -eq 1) { throw "The node did not start. Details in $NodeErrLog" }
                    break
                }
                Start-Sleep -Seconds 2
            }
            if ($online) {
                # Publica la dirección corta en la red, así cualquiera puede pagarte con ella.
                & $Zoka quantic-pq-wallet publish-address --network $Network --dir $Data --name $Wallet --api $Api 2>&1 | Out-Null
                if ($LASTEXITCODE -ne 0 -and $round -eq 1) { Say "Your short address could not be published yet; the full one always works." "Yellow" }
                if ($round -eq 1) {
                    Say ""
                    Say "Mining rewards go to wallet '$Wallet': $short" "Cyan"
                    Say "The node's log is $NodeLog" "Cyan"
                }
                if ($miner) {
                    if ($round -eq 1) {
                        Say "XMRig starts as soon as the node is in step with the network." "Cyan"
                    }
                    # Si el nodo se cae mientras baja la cadena, sigue el camino de
                    # siempre: el aviso y otra vuelta a los 15 s.
                    $inStep = Wait-NodeInStep $node
                    if ($inStep -and $round -eq 1) {
                        Say "Mining with XMRig, $Threads of $cores CPU threads (-Threads n changes it). Ctrl+C stops both." "Cyan"
                        Say ""
                    }
                    # XMRig no termina si el nodo se cae (reintenta el Stratum
                    # para siempre): corre aparte, en esta misma consola, y se
                    # vigilan los dos.
                    while ($inStep -and -not $node.HasExited) {
                        $xmrigStarted = Get-Date
                        $xmrigProcess = Start-Process -FilePath $miner -NoNewWindow -PassThru `
                            -ArgumentList (Join-Arguments @("-o", $Stratum, "-u", $Wallet, "-p", "x", "-a", "rx/0", "-t", "$Threads"))
                        $null = $xmrigProcess.Handle  # sin esto, ExitCode queda vacío
                        while (-not $node.HasExited -and -not $xmrigProcess.HasExited) { Start-Sleep -Seconds 2 }
                        if ($node.HasExited) { break }
                        # Defender anota la detección un momento después de frenarlo.
                        Start-Sleep -Seconds 3
                        $detection = Get-AntivirusDetection -Since $xmrigStarted -ProcessId $xmrigProcess.Id
                        if ($detection) {
                            # El nodo sigue andando mientras el usuario decide.
                            Wait-AntivirusAllow $detection $miner
                            if (-not (Test-Path -LiteralPath $miner -PathType Leaf)) {
                                # También se llevó el archivo: si lo bajó este script, vuelve del zip verificado.
                                $kept = Join-Path (Split-Path -Parent $miner) $XmrigArchive
                                if (-not ((Test-Path -LiteralPath $kept -PathType Leaf) -and (Expand-Xmrig $kept $miner))) {
                                    throw "The antivirus removed $miner. Run 2-get-xmrig.cmd, then 3-start-mining.cmd again."
                                }
                            }
                            continue
                        }
                        Say "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') XMRig stopped (exit code $($xmrigProcess.ExitCode)). Starting it again in 10 s; Ctrl+C stops everything." "Yellow"
                        Start-Sleep -Seconds 7
                    }
                } else {
                    if ($round -eq 1) {
                        Say "XMRig was not found next to this script, so the node is waiting for miners." "Yellow"
                        Say "Get it with 2-get-xmrig.cmd and start this again, or start XMRig yourself with:" "Yellow"
                        Say "  xmrig -o $Stratum -u $Wallet -p x -a rx/0 -t $Threads" "Yellow"
                        Say "Ctrl+C stops the node." "Cyan"
                        Say ""
                    }
                    $shown = 0
                    while (-not $node.HasExited) {
                        Start-Sleep -Seconds 2
                        $lines = @(Get-Content -LiteralPath $NodeLog -ErrorAction SilentlyContinue)
                        if ($lines.Count -gt $shown) { $lines[$shown..($lines.Count - 1)] | ForEach-Object { Say $_ }; $shown = $lines.Count }
                    }
                }
            }
            Say "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') The node stopped. Details in $NodeErrLog. Starting it again in 15 s; Ctrl+C stops." "Yellow"
        } finally {
            if ($xmrigProcess -and -not $xmrigProcess.HasExited) {
                Stop-Process -Id $xmrigProcess.Id -Force -ErrorAction SilentlyContinue
            }
            $xmrigProcess = $null
            Stop-NodeProcess $node
        }
        Start-Sleep -Seconds 15
    }
}

# Arranque con Windows: un acceso directo en la carpeta Inicio de este usuario
# que abre "mine" minimizado al iniciar sesión, con las mismas opciones.
function Set-Autostart([bool]$On) {
    $startup = [Environment]::GetFolderPath("Startup")
    $link = Join-Path $startup "$AutostartName ($Wallet).lnk"
    if (-not $On) {
        if (Test-Path -LiteralPath $link) {
            Remove-Item -LiteralPath $link
            Say "Mining no longer starts with Windows (wallet '$Wallet')." "Cyan"
        } else {
            Say "Mining was not set to start with Windows for wallet '$Wallet'." "Cyan"
        }
        return
    }
    if (-not (Test-WalletExists)) {
        throw "There is no wallet '$Wallet' yet. Run 1-create-wallet.cmd (or restore-wallet.cmd) first."
    }
    $mineArgs = @("mine", "-Wallet", $Wallet)
    if ($Threads -gt 0) { $mineArgs += @("-Threads", "$Threads") }
    if ($StratumPort -ne $DefaultStratumPort) { $mineArgs += @("-StratumPort", "$StratumPort") }
    if ($Xmrig) { $mineArgs += @("-Xmrig", (Resolve-Path -LiteralPath $Xmrig).Path) }
    if ($Tor) { $mineArgs += @("-Tor", $Tor) }
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut($link)
    $lnk.TargetPath = Join-Path $env:WINDIR "System32\WindowsPowerShell\v1.0\powershell.exe"
    $lnk.Arguments = "-NoProfile -ExecutionPolicy Bypass -File " + (Join-Arguments (@($PSCommandPath) + $mineArgs))
    $lnk.WorkingDirectory = $Root
    $lnk.WindowStyle = 7  # minimizada
    $lnk.Description = "${Title}: mine with wallet '$Wallet'"
    $lnk.Save()
    Say "Mining now starts with Windows, minimized, when you sign in (wallet '$Wallet')." "Cyan"
    Say "It needs no password. To stop it from starting: dont-start-with-windows.cmd" "Cyan"
    Say "Shortcut: $link"
}

# Un error se muestra como una línea para el usuario, sin el volcado de
# PowerShell (que parece una falla aunque el script haya hecho lo correcto).
try {
switch ($Command) {
    "create-wallet" {
        if (Test-WalletExists) {
            Say "Wallet '$Wallet' is already in this folder, so there is nothing to create." "Green"
            Say "Next: 2-get-xmrig.cmd, then 3-start-mining.cmd. For a second wallet: zoka-miner.ps1 create-wallet -Wallet <name>" "Cyan"
            break
        }
        Say "A new wallet is protected by a password on this computer." "Cyan"
        $p1 = Read-Password "Choose a password"
        $p2 = Read-Password "Repeat the password"
        if ($p1 -ne $p2) { throw "The two passwords are different. Nothing was created." }
        if ($p1.Length -lt 8) { throw "Use at least 8 characters. Nothing was created." }
        Say ""
        Say "WRITE DOWN THE 24 WORDS BELOW, ON PAPER, AND KEEP THEM SAFE." "Yellow"
        Say "They are the only way to recover this wallet. They are shown only once," "Yellow"
        Say "and anyone who has them can spend your coins. Never type them on a website." "Yellow"
        Say ""
        Invoke-WithPassword $p1 { & $Zoka quantic-pq-wallet new --network $Network --dir $Data --name $Wallet --password-env ZOKA_CLI_PASSWORD }
        if ($LASTEXITCODE -ne 0) { throw "The wallet was not created." }
    }
    "restore-wallet" {
        if (Test-WalletExists) {
            Say "Wallet '$Wallet' is already in this folder, so nothing was restored over it." "Yellow"
            Say "To restore another wallet next to it: zoka-miner.ps1 restore-wallet -Wallet <name>, and mine with it: zoka-miner.ps1 mine -Wallet <name>" "Cyan"
            break
        }
        $phrase = Read-Password "Type your 24 words, separated by spaces (hidden)"
        $p1 = Read-Password "Choose a password for this computer"
        $p2 = Read-Password "Repeat the password"
        if ($p1 -ne $p2) { throw "The two passwords are different. Nothing was restored." }
        if ($p1.Length -lt 8) { throw "Use at least 8 characters. Nothing was restored." }
        $env:ZOKA_CLI_PHRASE = $phrase
        try {
            Say "Restored. Your address:" "Cyan"
            Invoke-WithPassword $p1 { & $Zoka quantic-pq-wallet restore --network $Network --dir $Data --name $Wallet --phrase-env ZOKA_CLI_PHRASE --password-env ZOKA_CLI_PASSWORD }
        } finally { Remove-Item Env:ZOKA_CLI_PHRASE -ErrorAction SilentlyContinue }
        if ($LASTEXITCODE -ne 0) { throw "The wallet was not restored." }
    }
    "address" {
        Say "Your address (share this one to get paid):" "Cyan"
        Get-Address
    }
    "view-key" {
        if (-not (Test-WalletExists)) { throw "There is no wallet '$Wallet' yet." }
        $p = Read-Password "Password of wallet '$Wallet'"
        Say "Your view key. It shows every payment and the balance of this wallet (paste it in" "Cyan"
        Say "$ViewKeyPage, which reads it inside your browser); it cannot spend." "Cyan"
        Say "Share it only as you would a bank statement: it cannot be revoked." "Yellow"
        Invoke-WithPassword $p { & $Zoka quantic-pq-wallet show-view-key --network $Network --dir $Data --name $Wallet --password-env ZOKA_CLI_PASSWORD --json } |
            ForEach-Object { if ($_ -match '"view_key":"([^"]+)"') { $Matches[1] } else { $_ } }
        if ($LASTEXITCODE -ne 0) { throw "Could not read the view key." }
    }
    "get-xmrig" { Get-Xmrig }
    "mine" { Start-Mining }
    "autostart" { Set-Autostart (-not $Off) }
    "balance" {
        if (-not (Test-WalletExists)) { throw "There is no wallet '$Wallet' yet." }
        # Con el nodo andando, la copia de la wallet se pone al día con él antes de contar.
        $peer = @()
        if ((Test-NodeOnline) -and (Test-Path -LiteralPath $Descriptor)) {
            $peer = @("--peer", $Descriptor)
        } else {
            Say "The node is not running: this is the balance as of the last time it ran." "Yellow"
        }
        $p = Read-Password "Password of wallet '$Wallet'"
        Invoke-WithPassword $p { & $Zoka quantic-pq-wallet balance --network $Network --dir $Data --name $Wallet --password-env ZOKA_CLI_PASSWORD --api $Api @peer }
    }
    "status" {
        if (-not (Test-NodeOnline)) { Say "The node is not running."; break }
        $s = Invoke-RestMethod -Uri "$Api/status" -TimeoutSec 5
        Say ("Height {0} | peers {1} out, {2} in | XMRig miners {3} | blocks found this session {4}" -f
            $s.height, $s.peers.outbound, $s.peers.inbound, $s.stratum.miners, $s.stratum.blocks_found)
    }
    "node-id" {
        # Los dos identificadores públicos que fija el manifiesto de una semilla.
        # Crea la identidad del nodo si todavía no existe; no muestra secretos.
        New-Item -ItemType Directory -Force -Path $NodeDir | Out-Null
        $env:ZOKA_PQ_PASSWORD = Get-NodeSecret
        try {
            $out = (& $Zoka quantic-pq-node identity --network $Network --identity (Join-Path $NodeDir "node.identity") 2>&1 | Out-String)
        } finally {
            Remove-Item Env:ZOKA_PQ_PASSWORD -ErrorAction SilentlyContinue
        }
        if ($LASTEXITCODE -ne 0) { throw "Could not read the node's identity: $out" }
        $entry = ($out | ConvertFrom-Json).seed_entry
        Say "Endpoint id:   $($entry.endpoint_id)"
        Say "ML-DSA key id: $($entry.ml_dsa_key_id)"
        Say "Both are public. To offer this node as a seed, keep it running all day and send them to the Zoka team." "Cyan"
    }
    default {
        Say "$Title. Commands:"
        Say "  create-wallet   a new wallet (shows its 24 words once)"
        Say "  restore-wallet  a wallet from its 24 words"
        Say "  get-xmrig       download XMRig $XmrigVersion from its official releases and check its SHA-256"
        Say "  address         the address you share to get paid"
        Say "  view-key        a key that shows your balance in the explorer and cannot spend"
        Say "  mine            run the node, and XMRig if it is next to this script (-Threads n); restarts them if they stop"
        Say "  autostart       start mining when you sign in to Windows (autostart -Off undoes it)"
        Say "  balance         your balance"
        Say "  status          height, peers and miners"
        Say "  node-id         this node's public ids, to offer it as a seed"
        Say "Options: -Wallet <name> (default: miner), -Threads n, -StratumPort n (default: $DefaultStratumPort), -Xmrig <path to xmrig.exe>,"
        Say "  -Tor 127.0.0.1:9150 (optional Tor mode, through a running Tor such as Tor Browser's)."
        Say "Data lives in .\data next to this script."
    }
}
} catch {
    Say ""
    Say $_.Exception.Message "Red"
    exit 1
}
