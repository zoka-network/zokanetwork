# Mainnet de Zoka Quantic en los dos VPS, al lado de la testnet (fase 4 de
# docs/HOJA-MAINNET.md; el procedimiento esta en docs/MAINNET-VPS.md).
# Corre un paso de scripts/vps/mainnet-vps.sh en cada VPS. No toca nada de la
# testnet: ni zoka-seed, ni /usr/local/bin/zoka, ni sus claves, ni el faucet.
#
#   -Paso preparar  -Binary <zoka de Linux>
#         usuario zoka-mainnet, carpetas, binario /usr/local/bin/zoka-mainnet,
#         identidad P2P nueva, ufw 4435/udp y el servicio zoka-mainnet escrito
#         SIN encender. Deja en scripts\mainnet-semillas-publicas.json las dos
#         entradas para el manifiesto (solo datos publicos).
#   -Paso clave
#         ceremonia: la clave de autoridad de cada VPS, creada alli y cifrada
#         con una contrasena al azar que solo ve systemd. Deja en
#         scripts\autoridad-mainnet-publicas.json las dos entradas publicas.
#   -Paso respaldo  -Destino <carpeta> -DestinoClave <otra carpeta>
#         copia sin conexion: los dos archivos cifrados de cada VPS a -Destino
#         y su contrasena a -DestinoClave (por ejemplo, dos pendrives). No
#         muestra nada en pantalla.
#   -Paso tesoreria -Treasury <archivo .json>        (solo el VPS 1)
#   -Paso tunel     -TunnelCredentials <json> -TunnelId <uuid> -ApiHostname <nombre>   (solo el VPS 1)
#   -Paso encender  -Genesis <genesis-block.json>
#         dia L: el VPS 1 importa el bloque 1 y enciende; el VPS 2 lo baja de el.
#   -Paso estado    solo lee.
#   -Paso onion  [-Destino <carpeta>]
#         la .onion de cada semilla para el Modo Tor (docs/MODO-TOR.md): Tor
#         reenvia <onion>:9445 al nodo. Deja en scripts\mainnet-onion-publicas.json
#         las dos direcciones para stream_address del manifiesto. Con -Destino
#         copia ahi las claves de las dos onion (sin conexion, como el respaldo).
#   -Paso pool -FeeTo <ZQKEY… de la billetera del pool>   (solo el VPS 2)
#         el pool de la mainnet al lado del de la testnet: Stratum 4444, comision
#         del 1 %, servicio zoka-pool-mainnet escrito y APAGADO.
#   -Paso pool-encender   dia L, despues de encender las semillas.
#
# Ensayo 3 (fase 5), en un servicio aparte (zoka-mainnet-ensayo) con claves
# descartables; zoka-mainnet y su clave real no se tocan:
#   -Paso ensayo-clave      la clave de ensayo de cada VPS; deja las entradas
#                           publicas en scripts\autoridad-ensayo-publicas.json
#   -Paso ensayo-binario    -Binary <zoka de Linux>: el binario del ensayo, aparte
#                           del de zoka-mainnet (/usr/local/bin/zoka-mainnet-ensayo)
#   -Paso ensayo-encender   -AuthorityFile <autoridad.json> -Manifest <manifiesto>
#                           -Opening <hora Unix> -Genesis <genesis-block.json>
#                           [-Base db4]: un ensayo nuevo en otra base, sin borrar la vieja
#   -Paso ensayo-tesoreria  -Treasury <archivo .json>   (solo el VPS 1)
#   -Paso ensayo-apagar     apaga, borra el servicio y la clave de ensayo
#
#   powershell -ExecutionPolicy Bypass -File .\scripts\vps-mainnet-instalar.ps1 -Paso preparar -Binary <zoka de Linux>
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('preparar', 'clave', 'respaldo', 'tesoreria', 'tunel', 'encender', 'estado', 'onion',
        'pool', 'pool-encender',
        'ensayo-clave', 'ensayo-binario', 'ensayo-encender', 'ensayo-tesoreria', 'ensayo-apagar')]
    [string]$Paso,
    [string]$Binary = '',
    [string]$Genesis = '',
    [string]$Treasury = '',
    [string]$TunnelCredentials = '',
    [string]$TunnelId = '',
    [string]$ApiHostname = '',
    [string]$AuthorityFile = '',
    [string]$Manifest = '',
    [string]$Opening = '',
    [string]$Base = '',
    [string]$FeeTo = '',
    [string]$Destino = '',
    [string]$DestinoClave = '',
    [string]$LabelPrefix = 'zoka-',
    [string]$Key = (Join-Path $HOME '.ssh\zoka_vps'),
    [string]$KnownHosts = (Join-Path $HOME '.ssh\known_hosts_zoka_vps')
)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$kit = Join-Path $here 'vps\mainnet-vps.sh'
$ssh = @('-p', '2222', '-i', $Key, '-o', "UserKnownHostsFile=$KnownHosts")
$scp = @('-P', '2222', '-i', $Key, '-o', "UserKnownHostsFile=$KnownHosts")
# VPS 1: semilla, explorador (API publica por el tunel) y tesoreria. VPS 2: semilla.
$targets = @(
    @{ ip = '13.140.206.10'; rol = 'explorador'; name = 'vps1' },
    @{ ip = '13.140.206.11'; rol = 'semilla'; name = 'vps2' }
)
$remoteDir = '/root/zoka-mainnet-kit'

function Invoke-Remote([string]$ip, [string]$command) {
    $out = & ssh @ssh "root@$ip" $command
    if ($LASTEXITCODE -ne 0) {
        $out | Write-Output
        throw "fallo en $ip (codigo $LASTEXITCODE): no se sigue con el resto"
    }
    return $out
}

function Send-File([string]$ip, [string]$local, [string]$remote) {
    & scp @scp $local "root@${ip}:$remote"
    if ($LASTEXITCODE -ne 0) { throw "no se pudo subir $local a $ip" }
}

function Send-Kit([string]$ip) {
    Invoke-Remote $ip "install -d -m 0700 $remoteDir" | Out-Null
    Send-File $ip $kit "$remoteDir/mainnet-vps.sh"
    # El .sh va con LF (.gitattributes), pero por las dudas.
    Invoke-Remote $ip "sed -i 's/\r`$//' $remoteDir/mainnet-vps.sh" | Out-Null
}

function Get-Value($lines, [string]$name) {
    $line = $lines | Where-Object { $_ -like "$name=*" } | Select-Object -Last 1
    if (-not $line) { return $null }
    return $line.Substring($name.Length + 1)
}

switch ($Paso) {
    'preparar' {
        if (-not $Binary) { throw 'falta -Binary (el zoka de Linux de la release)' }
        $Binary = (Resolve-Path $Binary).Path
        $sha = (Get-FileHash -Algorithm SHA256 $Binary).Hash.ToLower()
        Write-Output "Binario: $Binary"
        Write-Output "SHA-256: $sha"
        $seeds = @()
        foreach ($t in $targets) {
            Write-Output "== $($t.ip) ($($t.rol))"
            Send-Kit $t.ip
            Send-File $t.ip $Binary "$remoteDir/zoka.new"
            Invoke-Remote $t.ip "echo '$sha  $remoteDir/zoka.new' | sha256sum -c -" | Write-Output
            $out = Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh preparar $remoteDir/zoka.new $($t.rol) && rm -f $remoteDir/zoka.new"
            $out | Write-Output
            $seed = Get-Value $out 'SEMILLA'
            if (-not $seed) { throw "no llegaron los ids de la semilla de $($t.ip)" }
            $entry = $seed | ConvertFrom-Json
            $seeds += [ordered]@{
                label            = "mainnet-$($t.name)"
                operator         = 'Zoka Network'
                endpoint_id      = $entry.endpoint_id
                ml_dsa_key_id    = $entry.ml_dsa_key_id
                direct_addresses = @($entry.direct_addresses)
                status           = 'active'
            }
        }
        $outFile = Join-Path $here 'mainnet-semillas-publicas.json'
        ConvertTo-Json -InputObject $seeds -Depth 4 | Set-Content -Path $outFile -Encoding ascii
        Write-Output ''
        Write-Output "Listo. Entradas para seed_nodes de docs\quantic-pq-mainnet-network.v1.json en $outFile"
        Write-Output 'El servicio zoka-mainnet quedo escrito y apagado: se enciende el dia L.'
    }
    'clave' {
        $entries = @()
        foreach ($t in $targets) {
            Write-Output "== $($t.ip)"
            Send-Kit $t.ip
            $out = Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh clave $LabelPrefix$($t.name)"
            $out | Where-Object { $_ -like 'ESTADO=*' } | Write-Output
            $json = Get-Value $out 'ENTRADA'
            if (-not $json) { throw "no llego la entrada publica de $($t.ip)" }
            $entry = $json | ConvertFrom-Json
            Write-Output "  label $($entry.label), ed25519 $($entry.ed25519)"
            $entries += $entry
        }
        $outFile = Join-Path $here 'autoridad-mainnet-publicas.json'
        ConvertTo-Json -InputObject $entries -Depth 3 | Set-Content -Path $outFile -Encoding ascii
        Write-Output ''
        Write-Output "Listo. Las dos entradas publicas quedaron en $outFile (nada secreto)."
        Write-Output 'Siguiente: la clave de la PC y el respaldo sin conexion (-Paso respaldo).'
    }
    'respaldo' {
        if (-not $Destino -or -not $DestinoClave) { throw 'faltan -Destino (archivos cifrados) y -DestinoClave (contrasenas)' }
        if (-not (Test-Path $Destino) -or -not (Test-Path $DestinoClave)) { throw 'las dos carpetas tienen que existir' }
        $a = (Resolve-Path $Destino).Path
        $b = (Resolve-Path $DestinoClave).Path
        if ($a.Substring(0, 2) -eq $b.Substring(0, 2)) {
            throw 'los archivos y las contrasenas van en medios distintos (por ejemplo, dos pendrives)'
        }
        foreach ($t in $targets) {
            Write-Output "== $($t.ip)"
            $dir = Join-Path $a "mainnet-$($t.name)"
            New-Item -ItemType Directory -Force $dir | Out-Null
            & scp @scp "root@$($t.ip):/var/lib/zoka-mainnet-authority/checkpoint-authority.key" "root@$($t.ip):/var/lib/zoka-mainnet-authority/checkpoint-authority-mldsa.key" $dir
            if ($LASTEXITCODE -ne 0) { throw "no se pudieron copiar los archivos cifrados de $($t.ip)" }
            & scp @scp "root@$($t.ip):/etc/zoka-mainnet/authority.env" (Join-Path $b "mainnet-$($t.name)-authority.env")
            if ($LASTEXITCODE -ne 0) { throw "no se pudo copiar la contrasena de $($t.ip)" }
            Get-ChildItem $dir | ForEach-Object { Write-Output "  $($_.Name)  $((Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLower())" }
        }
        Write-Output ''
        Write-Output 'Listo. Guardar los dos medios por separado y sin conexion; no dejar copias en la PC.'
    }
    'tesoreria' {
        if (-not $Treasury) { throw 'falta -Treasury (el archivo publico de la tesoreria)' }
        $t = $targets[0]
        Send-Kit $t.ip
        Send-File $t.ip (Resolve-Path $Treasury).Path "$remoteDir/treasury.json"
        Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh tesoreria $remoteDir/treasury.json" | Write-Output
    }
    'tunel' {
        if (-not $TunnelCredentials -or -not $TunnelId -or -not $ApiHostname) {
            throw 'faltan -TunnelCredentials, -TunnelId y -ApiHostname (ver docs/MAINNET-VPS.md)'
        }
        $t = $targets[0]
        Send-Kit $t.ip
        Send-File $t.ip (Resolve-Path $TunnelCredentials).Path "$remoteDir/tunnel.json"
        Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh tunel $remoteDir/tunnel.json $TunnelId $ApiHostname" | Write-Output
        Write-Output "Falta la ruta DNS (la crea el usuario): cloudflared tunnel route dns $TunnelId $ApiHostname"
    }
    'encender' {
        if (-not $Genesis) { throw 'falta -Genesis (el genesis-block.json del dia L)' }
        $g = (Resolve-Path $Genesis).Path
        Write-Output "Bloque 1: $g"
        Write-Output "SHA-256: $((Get-FileHash -Algorithm SHA256 $g).Hash.ToLower())"
        foreach ($t in $targets) {
            Write-Output "== $($t.ip) ($($t.rol))"
            Send-Kit $t.ip
            if ($t.rol -eq 'explorador') {
                Send-File $t.ip $g "$remoteDir/genesis-block.json"
                Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh encender $remoteDir/genesis-block.json" | Write-Output
            } else {
                Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh encender" | Write-Output
            }
        }
        Write-Output ''
        Write-Output 'Listo: las dos semillas de la mainnet andan y firman.'
    }
    'estado' {
        foreach ($t in $targets) {
            Write-Output "== $($t.ip)"
            Send-Kit $t.ip
            Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh estado" | Write-Output
        }
    }
    'onion' {
        if ($Destino -and -not (Test-Path $Destino)) { throw "-Destino tiene que existir: $Destino" }
        $onions = @()
        foreach ($t in $targets) {
            Write-Output "== $($t.ip) ($($t.rol))"
            Send-Kit $t.ip
            $out = Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh onion"
            $out | Write-Output
            $onion = Get-Value $out 'ONION'
            if (-not $onion) { throw "no llego la onion de $($t.ip)" }
            $onions += [ordered]@{ label = "mainnet-$($t.name)"; ip = $t.ip; stream_address = $onion }
            if ($Destino) {
                $dir = Join-Path (Resolve-Path $Destino).Path "mainnet-$($t.name)-onion"
                New-Item -ItemType Directory -Force $dir | Out-Null
                $src = '/var/lib/tor/zoka-mainnet'
                & scp @scp "root@$($t.ip):$src/hs_ed25519_secret_key" "root@$($t.ip):$src/hs_ed25519_public_key" "root@$($t.ip):$src/hostname" $dir
                if ($LASTEXITCODE -ne 0) { throw "no se pudieron copiar las claves de la onion de $($t.ip)" }
                Get-ChildItem $dir | ForEach-Object { Write-Output "  $($_.Name)  $((Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLower())" }
            }
        }
        $outFile = Join-Path $here 'mainnet-onion-publicas.json'
        ConvertTo-Json -InputObject $onions -Depth 3 | Set-Content -Path $outFile -Encoding ascii
        Write-Output ''
        Write-Output "Listo. Las direcciones (publicas) para stream_address quedaron en $outFile."
        if (-not $Destino) { Write-Output 'Las claves de las onion no se copiaron: correr de nuevo con -Destino para el respaldo.' }
    }
    'pool' {
        if (-not $FeeTo.StartsWith('ZQKEY')) { throw 'falta -FeeTo: la ZQKEY completa de la billetera del pool' }
        $t = $targets[1]
        Write-Output "== $($t.ip) ($($t.rol))"
        Send-Kit $t.ip
        Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh pool $FeeTo" | Write-Output
    }
    'pool-encender' {
        $t = $targets[1]
        Write-Output "== $($t.ip) ($($t.rol))"
        Send-Kit $t.ip
        Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh pool-encender" | Write-Output
    }
    'ensayo-clave' {
        $entries = @()
        foreach ($t in $targets) {
            Write-Output "== $($t.ip)"
            Send-Kit $t.ip
            $out = Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh ensayo-clave ensayo-$($t.name)"
            $out | Where-Object { $_ -like 'ESTADO=*' } | Write-Output
            $json = Get-Value $out 'ENTRADA'
            if (-not $json) { throw "no llego la entrada publica de ensayo de $($t.ip)" }
            $entries += ($json | ConvertFrom-Json)
        }
        $outFile = Join-Path $here 'autoridad-ensayo-publicas.json'
        ConvertTo-Json -InputObject $entries -Depth 3 | Set-Content -Path $outFile -Encoding ascii
        Write-Output "Listo. Entradas publicas de ensayo en $outFile (claves descartables)."
    }
    'ensayo-binario' {
        if (-not $Binary) { throw 'falta -Binary (el zoka de Linux del ensayo)' }
        $Binary = (Resolve-Path $Binary).Path
        $sha = (Get-FileHash -Algorithm SHA256 $Binary).Hash.ToLower()
        Write-Output "Binario del ensayo: $Binary"
        Write-Output "SHA-256: $sha"
        foreach ($t in $targets) {
            Write-Output "== $($t.ip)"
            Send-Kit $t.ip
            Send-File $t.ip $Binary "$remoteDir/zoka-ensayo.new"
            Invoke-Remote $t.ip "echo '$sha  $remoteDir/zoka-ensayo.new' | sha256sum -c -" | Write-Output
            Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh ensayo-binario $remoteDir/zoka-ensayo.new && rm -f $remoteDir/zoka-ensayo.new" | Write-Output
        }
    }
    'ensayo-encender' {
        if (-not $AuthorityFile -or -not $Manifest -or -not $Opening -or -not $Genesis) {
            throw 'faltan -AuthorityFile, -Manifest, -Opening y -Genesis'
        }
        if ($Opening -notmatch '^[0-9]{10}$') { throw '-Opening es una hora Unix en segundos' }
        if ($Base -and $Base -notmatch '^db[a-z0-9-]*$') { throw '-Base se llama db, db4 o parecido' }
        $g = (Resolve-Path $Genesis).Path
        Write-Output "Bloque 1 del ensayo: SHA-256 $((Get-FileHash -Algorithm SHA256 $g).Hash.ToLower())"
        foreach ($t in $targets) {
            Write-Output "== $($t.ip) ($($t.rol))"
            Send-Kit $t.ip
            Send-File $t.ip (Resolve-Path $AuthorityFile).Path "$remoteDir/ensayo-autoridad.json"
            Send-File $t.ip (Resolve-Path $Manifest).Path "$remoteDir/ensayo-manifiesto.json"
            Send-File $t.ip $g "$remoteDir/ensayo-genesis-block.json"
            Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh ensayo-encender $remoteDir/ensayo-autoridad.json $remoteDir/ensayo-manifiesto.json $Opening $remoteDir/ensayo-genesis-block.json $Base" | Write-Output
        }
    }
    'ensayo-tesoreria' {
        if (-not $Treasury) { throw 'falta -Treasury' }
        $t = $targets[0]
        Send-Kit $t.ip
        Send-File $t.ip (Resolve-Path $Treasury).Path "$remoteDir/ensayo-treasury.json"
        Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh ensayo-tesoreria $remoteDir/ensayo-treasury.json" | Write-Output
    }
    'ensayo-apagar' {
        foreach ($t in $targets) {
            Write-Output "== $($t.ip)"
            Send-Kit $t.ip
            Invoke-Remote $t.ip "bash $remoteDir/mainnet-vps.sh ensayo-apagar" | Write-Output
        }
    }
}
