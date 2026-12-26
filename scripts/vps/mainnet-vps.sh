#!/usr/bin/env bash
# La mainnet de Zoka Quantic en un VPS que ya es semilla de la testnet
# (scripts/vps/semilla-vps.sh). Va al lado de la testnet y no la toca: tiene
# usuario, carpetas, binario, puertos y servicio propios. Es la fase 4 de
# docs/HOJA-MAINNET.md, y el procedimiento completo está en docs/MAINNET-VPS.md.
#
# Lo corre como root scripts/vps-mainnet-instalar.ps1, un paso por vez:
#
#   mainnet-vps.sh preparar <binario zoka para Linux> <explorador|semilla>
#   mainnet-vps.sh clave <etiqueta>                (ceremonia de claves)
#   mainnet-vps.sh tesoreria <archivo .json>       (solo el explorador)
#   mainnet-vps.sh tunel <credenciales .json> <id del túnel> <hostname>   (solo el explorador)
#   mainnet-vps.sh encender [genesis-block.json]   (día L)
#   mainnet-vps.sh estado                          (solo lee)
#   mainnet-vps.sh onion                           (la .onion de la semilla, para el Modo Tor)
#   mainnet-vps.sh pool <ZQKEY… de la billetera del pool>   (solo el VPS 2)
#   mainnet-vps.sh pool-encender                   (día L, después de encender)
#
# El ensayo 3 (fase 5) corre en un servicio aparte, zoka-mainnet-ensayo, con
# su base y una clave de autoridad descartable: zoka-mainnet, su base y su
# clave real quedan vírgenes para el día L (docs/MAINNET-VPS.md, punto 7).
#
#   mainnet-vps.sh ensayo-clave <etiqueta>
#   mainnet-vps.sh ensayo-binario <binario zoka para Linux>
#   mainnet-vps.sh ensayo-encender <autoridad.json> <manifiesto.json> <apertura Unix> <genesis-block.json> [base]
#   mainnet-vps.sh ensayo-tesoreria <archivo .json> (solo el explorador)
#   mainnet-vps.sh ensayo-apagar
#
# Un ensayo nuevo (el 4, con la prueba v5 de T1) no borra el anterior: trae su
# binario (ensayo-binario, en /usr/local/bin/zoka-mainnet-ensayo, aparte del
# de zoka-mainnet) y su base (el quinto argumento, por ejemplo db4). La base
# vieja queda en la carpeta del ensayo, para borrarla a mano.
#
# Cada paso se puede repetir: no pisa la identidad, la clave de autoridad, la
# cadena ni las contraseñas. Las contraseñas no se muestran nunca. Nada de esto
# mina: Contabo no permite minar en sus VPS.
set -euo pipefail

USR=zoka-mainnet
DATA=/var/lib/zoka-mainnet
AUTH=/var/lib/zoka-mainnet-authority
ETC=/etc/zoka-mainnet
BIN=/usr/local/bin/zoka-mainnet
UNIT=/etc/systemd/system/zoka-mainnet.service
TUNNEL_UNIT=/etc/systemd/system/zoka-mainnet-tunnel.service
# El ensayo 3: todo lo suyo en una carpeta y un servicio aparte.
ENSAYO=/var/lib/zoka-mainnet-ensayo
ENSAYO_UNIT=/etc/systemd/system/zoka-mainnet-ensayo.service
ENSAYO_BIN=/usr/local/bin/zoka-mainnet-ensayo
# El pool de la mainnet (docs/POOL-SERVIDOR.md, decisión del 23/12): en el
# VPS 2, al lado del pool de la testnet, con usuario, base, puertos y servicio
# propios. El Stratum va en el 4444 porque el 3333 de esta IP es el de la
# testnet. No mina: arma plantillas y verifica los aciertos de los mineros.
POOL_USR=zokapool-mainnet
POOL_DATA=/var/lib/zoka-pool-mainnet
POOL_ENV=/etc/zoka-pool-mainnet.env
POOL_UNIT=/etc/systemd/system/zoka-pool-mainnet.service
POOL_API=127.0.0.1:9250
POOL_PUBLIC_API=127.0.0.1:9251
POOL_P2P=4436
POOL_STRATUM=0.0.0.0:4444
POOL_STRATUM_NAME=stratum.pool.zoka.network:4444
POOL_FEE=1
# Puertos propios (la testnet usa 4433/udp, 9180, 9181, 9190 y 9444).
API=127.0.0.1:9240
PUBLIC_API=127.0.0.1:9241
P2P_PORT=4435   # 4433 = semilla de la testnet; 4434 = pool de la testnet en el VPS 2
# La .onion de la semilla (docs/MODO-TOR.md): Tor reenvía <onion>:9445 al
# transporte de flujos del nodo, que escucha solo en el loopback. Es lo que
# marcan un nodo en Modo Tor y ZKAPriv por Tor. La testnet usa el 9444.
ONION_DIR=/var/lib/tor/zoka-mainnet
ONION_PORT=9445
# Límites de memoria: medido el 17/12, la semilla de la testnet usa 0,8-1 GB
# de RSS y su cgroup llegó a 2,5-2,7 GB (con la caché de archivos) al
# convertir la base a la 5.4.1. El kernel libera primero la caché.
MEMORY_HIGH=2G
MEMORY_MAX=3G

die() { echo "ERROR: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "correrlo como root"

# Las dos mitades de la clave, cifradas: un archivo cifrado empieza con «{».
clave_cifrada() {
    local f
    for f in checkpoint-authority.key checkpoint-authority-mldsa.key; do
        [ -s "$AUTH/$f" ] || return 1
        [ "$(head -c 1 "$AUTH/$f")" = "{" ] || return 1
    done
    [ -s "$ETC/authority.env" ]
}

puerto_libre() {
    # $1 = udp|tcp, $2 = puerto. Libre, o tomado por el nodo de la mainnet.
    local owner
    owner="$(ss -Hlnp -A "$1" "sport = :$2" 2>/dev/null || true)"
    [ -z "$owner" ] && return 0
    systemctl is-active --quiet zoka-mainnet && grep -q zoka-mainnet <<< "$owner" && return 0
    systemctl is-active --quiet zoka-mainnet-ensayo && grep -q zoka-mainnet <<< "$owner" && return 0
    return 1
}

# Las opciones del transporte de flujos, si la semilla ya tiene su .onion
# (paso onion). Las usan el nodo real y el del ensayo: nunca andan a la vez.
flujo_onion() {
    [ -s "$ETC/onion" ] || return 0
    echo "--stream-listen 127.0.0.1:$ONION_PORT --stream-address $(cat "$ETC/onion")"
}

# Aislamiento extra de cada servicio (26/12/2026), en un drop-in aparte: no
# cambia qué archivos toca el servicio (eso lo fija la unidad), le quita
# kernel, dispositivos, capacidades y espacios de nombres que no usa. Sin
# MemoryDenyWriteExecute: RandomX compila su código al vuelo.
# Uso: endurecer UNIDAD [líneas más para [Service]]
endurecer() {
    local dir="/etc/systemd/system/$1.service.d"
    install -d -m 0755 "$dir"
    {
        echo "[Service]"
        echo "PrivateDevices=yes"
        echo "ProtectKernelTunables=yes"
        echo "ProtectKernelModules=yes"
        echo "ProtectKernelLogs=yes"
        echo "ProtectControlGroups=yes"
        echo "ProtectClock=yes"
        echo "ProtectHostname=yes"
        echo "ProtectProc=invisible"
        echo "RestrictNamespaces=yes"
        echo "RestrictRealtime=yes"
        echo "RestrictSUIDSGID=yes"
        echo "LockPersonality=yes"
        echo "SystemCallArchitectures=native"
        echo "# iroh lista las interfaces de red por netlink."
        echo "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK"
        echo "# Puertos altos y usuario propio: ninguna capacidad."
        echo "CapabilityBoundingSet="
        echo "AmbientCapabilities="
        if [ -n "${2:-}" ]; then printf '%s\n' "$2"; fi
    } > "$dir/50-endurecer.conf"
    chmod 0644 "$dir/50-endurecer.conf"
}

# El servicio sale de lo que hay: el rol, la clave cifrada y el archivo de la
# tesorería. Se escribe de nuevo en cada paso, nunca se habilita solo.
escribir_unidad() {
    local rol extra="" authority_env=""
    rol="$(cat "$ETC/rol")"
    if [ "$rol" = explorador ]; then
        extra="--public-api $PUBLIC_API --tx-index yes"
        if [ -s "$ETC/treasury.json" ]; then
            extra="$extra --treasury $ETC/treasury.json"
        fi
    fi
    if clave_cifrada; then
        extra="$extra --authority $AUTH"
        authority_env="EnvironmentFile=$ETC/authority.env"
    fi
    extra="$extra $(flujo_onion)"
    cat > "$UNIT" << EOF
[Unit]
Description=Zoka Quantic Mainnet seed ($rol)
After=network-online.target
Wants=network-online.target

[Service]
User=$USR
Group=$USR
# Las contraseñas de la identidad y de la clave de autoridad, en archivos de
# root (0600) que lee systemd antes de bajar al usuario del nodo.
EnvironmentFile=$ETC/node.env
$authority_env
ExecStart=$BIN quantic-pq-node serve --network mainnet --db $DATA/db --identity $DATA/node.identity --api $API --bind 0.0.0.0:$P2P_PORT $extra
Restart=always
RestartSec=15
KillSignal=SIGINT
TimeoutStopSec=60
MemoryHigh=$MEMORY_HIGH
MemoryMax=$MEMORY_MAX
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ReadWritePaths=$DATA
ReadOnlyPaths=$AUTH
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
    endurecer zoka-mainnet
    systemctl daemon-reload
}

preparar() {
    local src="${1:?preparar <binario> <explorador|semilla>}" rol="${2:?preparar <binario> <explorador|semilla>}"
    [ "$rol" = explorador ] || [ "$rol" = semilla ] || die "el rol es explorador o semilla"
    [ -x "$src" ] || chmod 0755 "$src"
    "$src" --version | grep -q '^zoka ' || die "$src no es un binario de zoka"
    command -v ufw > /dev/null || die "falta ufw: el VPS no pasó por semilla-vps.sh"
    puerto_libre udp "$P2P_PORT" || die "el puerto $P2P_PORT/udp ya está en uso"
    puerto_libre tcp "${API##*:}" || die "el puerto ${API##*:}/tcp ya está en uso"
    [ "$rol" = semilla ] || puerto_libre tcp "${PUBLIC_API##*:}" || die "el puerto ${PUBLIC_API##*:}/tcp ya está en uso"

    id -u "$USR" > /dev/null 2>&1 \
        || useradd --system --home-dir "$DATA" --create-home --shell /usr/sbin/nologin "$USR"
    install -d -o "$USR" -g "$USR" -m 0700 "$DATA" "$AUTH"
    install -d -o root -g "$USR" -m 0750 "$ETC"
    echo "$rol" > "$ETC/rol"

    # El binario propio: actualizar la testnet (vps-actualizar-binario.ps1,
    # /usr/local/bin/zoka) no cambia el de la mainnet.
    if systemctl is-active --quiet zoka-mainnet && ! cmp -s "$src" "$BIN"; then
        die "el nodo de la mainnet está andando: el binario no se cambia con este paso"
    fi
    install -m 0755 "$src" "$BIN"

    # La contraseña de la identidad: 32 bytes al azar, solo para root y systemd.
    if [ ! -s "$ETC/node.env" ]; then
        (umask 077; printf 'ZOKA_PQ_PASSWORD=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$ETC/node.env")
    fi
    chmod 0600 "$ETC/node.env"
    chown root:root "$ETC/node.env"

    # La identidad P2P de la mainnet, nueva: no es la de la semilla de la testnet.
    local ids
    ids="$(set -a; . "$ETC/node.env"; set +a; runuser -u "$USR" -w ZOKA_PQ_PASSWORD -- \
        "$BIN" quantic-pq-node identity --network mainnet --identity "$DATA/node.identity")"
    chmod 0600 "$DATA/node.identity"

    ufw allow "$P2P_PORT/udp" comment 'zoka mainnet p2p' > /dev/null

    # Una unidad nueva queda sin habilitar; si ya estaba habilitada (día L o
    # después), sigue así.
    escribir_unidad

    local endpoint mldsa ip
    endpoint="$(sed -n 's/.*"endpoint_id": *"\([0-9a-f]*\)".*/\1/p' <<< "$ids")"
    mldsa="$(sed -n 's/.*"ml_dsa_key_id": *"\([0-9a-f]*\)".*/\1/p' <<< "$ids")"
    ip="$(hostname -I | awk '{print $1}')"
    [ -n "$endpoint" ] && [ -n "$mldsa" ] || die "la identidad no devolvió sus dos ids"
    printf '{"endpoint_id": "%s", "ml_dsa_key_id": "%s", "direct_addresses": ["%s:%s"]}\n' \
        "$endpoint" "$mldsa" "$ip" "$P2P_PORT" > "$ETC/semilla-publica.json"
    chmod 0644 "$ETC/semilla-publica.json"
    echo "VERSION=$("$BIN" --version)"
    echo "ROL=$rol"
    echo "SEMILLA=$(cat "$ETC/semilla-publica.json")"
    echo "SERVICIO=$(systemctl is-active zoka-mainnet 2>/dev/null || true) / $(systemctl is-enabled zoka-mainnet 2>/dev/null || true) (se enciende el día L, con el paso encender)"
}

clave() {
    local label="${1:?clave <etiqueta>}"
    [ -s "$ETC/rol" ] && [ -x "$BIN" ] || die "primero el paso preparar"
    if [ -e "$AUTH/checkpoint-authority.key" ] || [ -e "$AUTH/checkpoint-authority-mldsa.key" ]; then
        clave_cifrada || die "hay una clave en $AUTH sin cifrar o sin su contraseña: revisarla a mano"
        echo "ESTADO=ya-existia"
    else
        if [ ! -s "$ETC/authority.env" ]; then
            (umask 077; printf 'ZOKA_AUTHORITY_PASSWORD=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$ETC/authority.env")
        fi
        chmod 0600 "$ETC/authority.env"
        chown root:root "$ETC/authority.env"
        # authority-keygen imprime solo la entrada pública.
        runuser -u "$USR" -- "$BIN" quantic-pq-node authority-keygen --network mainnet \
            --authority "$AUTH" --label "$label" > "$ETC/autoridad-publica.json"
        chmod 0644 "$ETC/autoridad-publica.json"
        (set -a; . "$ETC/authority.env"; set +a
         runuser -u "$USR" -w ZOKA_AUTHORITY_PASSWORD -- "$BIN" quantic-pq-node authority-encrypt \
             --authority "$AUTH" > /dev/null)
        clave_cifrada || die "la clave no quedó cifrada"
        # authority-encrypt ya comprobó que las dos mitades cifradas se leen con
        # la contraseña. Antes del génesis, una clave perdida se reemplaza con
        # otra ceremonia sin costo; una copia en claro en el disco, en cambio,
        # es un riesgo durante semanas: se borra ya (docs/MAINNET-VPS.md).
        local f
        for f in "$AUTH"/*.plain-backup; do
            [ -e "$f" ] && shred -u "$f"
        done
        echo "ESTADO=creada"
    fi
    escribir_unidad
    echo "ENTRADA=$(python3 -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[1]))["entry"]))' "$ETC/autoridad-publica.json")"
}

tesoreria() {
    local src="${1:?tesoreria <archivo .json>}"
    [ "$(cat "$ETC/rol" 2>/dev/null)" = explorador ] || die "la tesorería va solo en el nodo del explorador"
    python3 - "$src" << 'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
assert d.get("schema") == "zoka-quantic-treasury-v1", "schema"
assert d.get("chain_id") == "zoka-quantic-mainnet", "chain_id"
labels = [w["label"] for w in d["wallets"]]
assert len(labels) == 3 and len(set(labels)) == 3, "tres billeteras distintas"
EOF
    install -o root -g "$USR" -m 0644 "$src" "$ETC/treasury.json"
    escribir_unidad
    if systemctl is-active --quiet zoka-mainnet; then
        systemctl restart zoka-mainnet
        echo "TESORERIA=instalada; el nodo se reinició para leerla"
    else
        echo "TESORERIA=instalada; el nodo la lee al encender"
    fi
}

tunel() {
    local cred="${1:?tunel <credenciales> <id> <hostname>}" id="${2:?}" host="${3:?}"
    [ "$(cat "$ETC/rol" 2>/dev/null)" = explorador ] || die "el túnel va solo en el nodo del explorador"
    command -v cloudflared > /dev/null || die "falta cloudflared (lo instaló la testnet en el VPS 1)"
    id -u cloudflared > /dev/null 2>&1 || die "falta el usuario cloudflared"
    # --post-quantum: X25519MLKEM768 sin caída a lo clásico y, desde la
    # 2026.12.2, el borde de Cloudflare autenticado con ML-DSA-44.
    local cfv
    cfv=$(cloudflared --version 2>/dev/null | grep -oE '[0-9]{4}\.[0-9]+\.[0-9]+' | head -1)
    [ "$(printf '%s\n' 2026.12.2 "$cfv" | sort -V | head -1)" = 2026.12.2 ] \
        || die "cloudflared $cfv: hace falta la 2026.12.2 o más nueva (apt-get install --only-upgrade cloudflared)"
    [[ "$id" =~ ^[0-9a-f-]{36}$ ]] || die "el id del túnel no es un UUID"
    [[ "$host" =~ ^[a-z0-9.-]+$ ]] || die "hostname inválido"
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["TunnelID"]==sys.argv[2]' "$cred" "$id" \
        || die "las credenciales no son de ese túnel"
    install -o root -g cloudflared -m 0640 "$cred" /etc/cloudflared/zoka-mainnet-api.json
    shred -u "$cred"
    cat > /etc/cloudflared/mainnet.yml << EOF
# Túnel de la mainnet: $host -> la API pública del nodo del explorador de la
# mainnet (serve --public-api $PUBLIC_API). Aparte del de la testnet
# (config.yml, api.zokascan.cc): cada uno se cae y se reinicia solo.
tunnel: $id
credentials-file: /etc/cloudflared/zoka-mainnet-api.json
ingress:
  - hostname: $host
    service: http://$PUBLIC_API
    originRequest:
      connectTimeout: 10s
  - service: http_status:404
EOF
    chown root:cloudflared /etc/cloudflared/mainnet.yml
    chmod 0640 /etc/cloudflared/mainnet.yml
    cat > "$TUNNEL_UNIT" << EOF
[Unit]
Description=Cloudflare tunnel for the mainnet API ($host)
After=network-online.target zoka-mainnet.service
Wants=network-online.target

[Service]
User=cloudflared
ExecStart=/usr/bin/cloudflared tunnel --no-autoupdate --config /etc/cloudflared/mainnet.yml run --post-quantum
Restart=always
RestartSec=10
MemoryMax=512M
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
EOF
    endurecer zoka-mainnet-tunnel "$(printf 'ProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes')"
    systemctl daemon-reload
    systemctl enable --now zoka-mainnet-tunnel > /dev/null 2>&1
    sleep 5
    echo "TUNEL=$(systemctl is-active zoka-mainnet-tunnel)"
}

encender() {
    local genesis="${1:-}"
    [ -s "$UNIT" ] && [ -s "$DATA/node.identity" ] || die "primero el paso preparar"
    clave_cifrada || die "falta la clave de autoridad cifrada: primero el paso clave"
    grep -q -- '--authority ' "$UNIT" || escribir_unidad
    if [ -n "$genesis" ]; then
        if [ -d "$DATA/db" ]; then
            echo "GENESIS=la base ya existe, no se importa"
        else
            install -o "$USR" -g "$USR" -m 0644 "$genesis" "$DATA/genesis-block.json"
            runuser -u "$USR" -- "$BIN" quantic-pq import-block --db "$DATA/db" --network mainnet \
                --in "$DATA/genesis-block.json"
            echo "GENESIS=importado"
        fi
    fi
    local since
    since="$(date '+%Y-%m-%d %H:%M:%S')"
    systemctl enable zoka-mainnet > /dev/null 2>&1
    systemctl restart zoka-mainnet
    local i started=no
    for i in $(seq 1 30); do
        sleep 4
        if journalctl -u zoka-mainnet -o cat --no-pager --since "$since" | grep -q 'has no genesis in this binary yet'; then
            systemctl stop zoka-mainnet
            systemctl disable zoka-mainnet > /dev/null 2>&1
            die "este binario no tiene el génesis: hace falta la release del día L"
        fi
        if journalctl -u zoka-mainnet -o cat --no-pager --since "$since" | grep '^{"announce"' | tail -1 \
            | grep -q '"checkpoint_authority":true'; then
            started=yes
            break
        fi
    done
    systemctl is-active zoka-mainnet
    [ "$started" = yes ] || die "el nodo no se anunció como autoridad en 2 minutos: mirar journalctl -u zoka-mainnet"
    echo "AUTORIDAD=si"
    curl -s --max-time 10 "http://$API/status" | head -c 300; echo
}

# --- La .onion de la semilla (Modo Tor) ---------------------------------------
# Un servicio onion de Tor que manda al transporte de flujos del nodo. Lo usan
# los nodos en Modo Tor (ZSilent) y ZKAPriv por Tor, que solo marcan semillas
# con .onion. Su dirección va al manifiesto de la mainnet (stream_address).
# Suma la onion sin tocar las que ya hubiera (la de la testnet en el VPS 1).
onion() {
    [ -s "$ETC/rol" ] && [ -s "$DATA/node.identity" ] || die "primero el paso preparar"
    if ! command -v tor > /dev/null; then
        apt-get update -qq
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq tor > /dev/null
    fi
    command -v tor > /dev/null || die "no se pudo instalar tor"
    puerto_libre tcp "$ONION_PORT" || die "el puerto $ONION_PORT/tcp ya está en uso"
    local torrc=/etc/tor/torrc
    [ -e "$torrc.antes-onion-mainnet" ] || cp -p "$torrc" "$torrc.antes-onion-mainnet"
    if ! grep -q "^HiddenServiceDir $ONION_DIR/*$" "$torrc"; then
        # Tor como servicio onion, sin puerto SOCKS para esta máquina (salvo
        # que el torrc ya diga otra cosa).
        grep -q '^SocksPort' "$torrc" || printf '\nSocksPort 0\n' >> "$torrc"
        cat >> "$torrc" << EOF

# Zoka Quantic Mainnet: la .onion de la semilla (mainnet-vps.sh onion).
HiddenServiceDir $ONION_DIR/
HiddenServicePort $ONION_PORT 127.0.0.1:$ONION_PORT
EOF
    fi
    # La recarga de tor@default verifica el torrc antes de aplicarlo y no
    # corta las onion que ya andan; si no estaba encendido, se enciende.
    if systemctl is-active --quiet tor@default; then
        systemctl reload tor@default || die "tor no aceptó el torrc nuevo (la copia vieja quedó en $torrc.antes-onion-mainnet)"
    else
        systemctl enable tor > /dev/null 2>&1 || true
        systemctl restart tor@default || die "tor no arrancó: mirar journalctl -u tor@default"
    fi
    local i host=""
    for i in $(seq 1 45); do
        if [ -s "$ONION_DIR/hostname" ]; then
            host="$(cat "$ONION_DIR/hostname")"
            break
        fi
        sleep 2
    done
    [[ "$host" =~ ^[a-z2-7]{56}\.onion$ ]] || die "Tor no creó la onion en 90 s: mirar journalctl -u tor@default"
    echo "$host:$ONION_PORT" > "$ETC/onion"
    chmod 0644 "$ETC/onion"
    if [ -s "$ETC/semilla-publica.json" ]; then
        python3 - "$ETC/semilla-publica.json" "$host:$ONION_PORT" << 'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
d["stream_address"] = sys.argv[2]
open(sys.argv[1], "w").write(json.dumps(d) + "\n")
EOF
    fi
    escribir_unidad
    if [ -e "$ENSAYO_UNIT" ] && [ -s "$ENSAYO/apertura" ]; then
        escribir_unidad_ensayo
    fi
    local s
    for s in zoka-mainnet zoka-mainnet-ensayo; do
        if systemctl is-active --quiet "$s"; then
            systemctl restart "$s"
            echo "REINICIADO=$s"
        fi
    done
    echo "ONION=$host:$ONION_PORT"
}

# --- Ensayo 3 -----------------------------------------------------------------
# Usa los puertos y la identidad P2P del nodo real (la identidad no firma
# checkpoints, y así las apps del ensayo llegan con las semillas del
# manifiesto), pero otra base y una clave de autoridad descartable, que firma
# sobre el bloque 1 del ensayo. Nunca a la vez que zoka-mainnet.

ensayo_clave_cifrada() {
    local f
    for f in checkpoint-authority.key checkpoint-authority-mldsa.key; do
        [ -s "$ENSAYO/authority/$f" ] || return 1
        [ "$(head -c 1 "$ENSAYO/authority/$f")" = "{" ] || return 1
    done
    [ -s "$ETC/ensayo-authority.env" ]
}

# El binario del ensayo: el suyo si se instaló uno, si no el de zoka-mainnet.
bin_ensayo() {
    if [ -x "$ENSAYO_BIN" ]; then echo "$ENSAYO_BIN"; else echo "$BIN"; fi
}

# La base del ensayo: db (el ensayo 3) u otra que se eligió al encender.
base_ensayo() {
    if [ -s "$ENSAYO/base" ]; then cat "$ENSAYO/base"; else echo db; fi
}

# La tesorería de cada base: la del ensayo 3 tiene claves de vista sin la
# clave de nullifiers, que el binario de T1 no acepta, así que una base nueva
# arranca sin tesorería hasta el paso ensayo-tesoreria.
tesoreria_ensayo() {
    local base
    base="$(base_ensayo)"
    if [ "$base" = db ]; then echo "$ENSAYO/treasury.json"; else echo "$ENSAYO/treasury-$base.json"; fi
}

escribir_unidad_ensayo() {
    local rol extra="" bin base tesoreria
    rol="$(cat "$ETC/rol")"
    bin="$(bin_ensayo)"
    base="$(base_ensayo)"
    tesoreria="$(tesoreria_ensayo)"
    if [ "$rol" = explorador ]; then
        extra="--public-api $PUBLIC_API --tx-index yes"
        if [ -s "$tesoreria" ]; then
            extra="$extra --treasury $tesoreria"
        fi
    fi
    extra="$extra $(flujo_onion)"
    cat > "$ENSAYO_UNIT" << EOF
[Unit]
Description=Zoka Quantic Mainnet, rehearsal ($rol, $base): a throwaway chain before the genesis
After=network-online.target
Wants=network-online.target
Conflicts=zoka-mainnet.service

[Service]
User=$USR
Group=$USR
EnvironmentFile=$ETC/node.env
EnvironmentFile=$ETC/ensayo-authority.env
# Solo cuentan mientras el binario no fije el génesis.
Environment=ZOKA_CHECKPOINT_AUTHORITY_FILE=$ENSAYO/autoridad.json
Environment=ZOKA_MAINNET_OPENING=$(cat "$ENSAYO/apertura")
ExecStart=$bin quantic-pq-node serve --network mainnet --pre-genesis yes --seeds $ENSAYO/manifiesto.json --db $ENSAYO/$base --identity $DATA/node.identity --api $API --bind 0.0.0.0:$P2P_PORT --authority $ENSAYO/authority $extra
Restart=always
RestartSec=15
KillSignal=SIGINT
TimeoutStopSec=60
MemoryHigh=$MEMORY_HIGH
MemoryMax=$MEMORY_MAX
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ReadWritePaths=$ENSAYO/$base
ReadOnlyPaths=$DATA $ENSAYO/authority
LimitNOFILE=65536
EOF
    endurecer zoka-mainnet-ensayo
    systemctl daemon-reload
}

ensayo_clave() {
    local label="${1:?ensayo-clave <etiqueta>}"
    [ -s "$ETC/rol" ] && [ -x "$BIN" ] || die "primero el paso preparar"
    install -d -o "$USR" -g "$USR" -m 0700 "$ENSAYO" "$ENSAYO/authority"
    if [ -e "$ENSAYO/authority/checkpoint-authority.key" ]; then
        ensayo_clave_cifrada || die "hay una clave de ensayo sin cifrar o sin su contraseña: revisarla a mano"
        echo "ESTADO=ya-existia"
    else
        (umask 077; printf 'ZOKA_AUTHORITY_PASSWORD=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$ETC/ensayo-authority.env")
        chown root:root "$ETC/ensayo-authority.env"
        runuser -u "$USR" -- "$BIN" quantic-pq-node authority-keygen --network mainnet \
            --authority "$ENSAYO/authority" --label "$label" > "$ENSAYO/autoridad-publica.json"
        (set -a; . "$ETC/ensayo-authority.env"; set +a
         runuser -u "$USR" -w ZOKA_AUTHORITY_PASSWORD -- "$BIN" quantic-pq-node authority-encrypt \
             --authority "$ENSAYO/authority" > /dev/null)
        ensayo_clave_cifrada || die "la clave de ensayo no quedó cifrada"
        local f
        for f in "$ENSAYO"/authority/*.plain-backup; do
            [ -e "$f" ] && shred -u "$f"
        done
        echo "ESTADO=creada"
    fi
    echo "ENTRADA=$(python3 -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[1]))["entry"]))' "$ENSAYO/autoridad-publica.json")"
}

ensayo_binario() {
    local src="${1:?ensayo-binario <binario zoka para Linux>}"
    [ -s "$ETC/rol" ] || die "primero el paso preparar"
    [ -x "$src" ] || chmod 0755 "$src"
    "$src" --version > /dev/null || die "el binario no arranca en este VPS"
    install -o root -g root -m 0755 "$src" "$ENSAYO_BIN.new"
    mv -f "$ENSAYO_BIN.new" "$ENSAYO_BIN"
    echo "BINARIO_ENSAYO=$("$ENSAYO_BIN" --version) $(sha256sum "$ENSAYO_BIN" | cut -d' ' -f1)"
}

ensayo_encender() {
    local autoridad="${1:?ensayo-encender <autoridad.json> <manifiesto.json> <apertura> <genesis-block.json> [base]}"
    local manifiesto="${2:?}" apertura="${3:?}" genesis="${4:?}" base="${5:-$(base_ensayo)}"
    systemctl is-active --quiet zoka-mainnet && die "zoka-mainnet está andando: el ensayo no corre al lado de la red real"
    ensayo_clave_cifrada || die "primero el paso ensayo-clave"
    [[ "$apertura" =~ ^[0-9]{10}$ ]] || die "la apertura es una hora Unix en segundos"
    [[ "$base" =~ ^db[a-z0-9-]*$ ]] || die "la base del ensayo se llama db, db4 o parecido"
    python3 - "$autoridad" "$manifiesto" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["entry"]["ed25519"])' "$ENSAYO/autoridad-publica.json")" << 'EOF'
import json, sys
a = json.load(open(sys.argv[1]))
assert a.get("schema") == "zoka-quantic-checkpoint-authority-v1", "autoridad: schema"
assert a.get("chain_id") == "zoka-quantic-mainnet", "autoridad: chain_id"
assert 1 <= a["threshold"] <= len(a["keys"]), "autoridad: umbral"
assert any(k["ed25519"] == sys.argv[3] for k in a["keys"]), "la clave de ensayo de este VPS no está en el archivo"
m = json.load(open(sys.argv[2]))
assert m.get("schema") == "zoka-quantic-stark-network-v1", "manifiesto: schema"
assert m.get("chain_id") == "zoka-quantic-mainnet", "manifiesto: chain_id"
assert m.get("seed_nodes"), "manifiesto sin semillas"
EOF
    install -o root -g "$USR" -m 0644 "$autoridad" "$ENSAYO/autoridad.json"
    install -o root -g "$USR" -m 0644 "$manifiesto" "$ENSAYO/manifiesto.json"
    echo "$apertura" > "$ENSAYO/apertura"
    if [ -d "$ENSAYO/$base" ]; then
        echo "GENESIS=la base $base ya existe, no se importa"
    else
        install -o "$USR" -g "$USR" -m 0644 "$genesis" "$ENSAYO/genesis-block-$base.json"
        runuser -u "$USR" -- env ZOKA_PRE_GENESIS=yes "$(bin_ensayo)" quantic-pq import-block --db "$ENSAYO/$base" \
            --network mainnet --in "$ENSAYO/genesis-block-$base.json"
        echo "GENESIS=importado en $base"
    fi
    echo "$base" > "$ENSAYO/base"
    escribir_unidad_ensayo
    local since i started=no
    since="$(date '+%Y-%m-%d %H:%M:%S')"
    systemctl restart zoka-mainnet-ensayo
    for i in $(seq 1 30); do
        sleep 4
        if journalctl -u zoka-mainnet-ensayo -o cat --no-pager --since "$since" | grep '^{"announce"' | tail -1 \
            | grep -q '"checkpoint_authority":true'; then
            started=yes
            break
        fi
    done
    echo "SERVICIO=$(systemctl is-active zoka-mainnet-ensayo)"
    [ "$started" = yes ] || die "el nodo del ensayo no se anunció como autoridad en 2 minutos: mirar journalctl -u zoka-mainnet-ensayo"
    echo "AUTORIDAD=si"
    curl -s --max-time 10 "http://$API/status" | head -c 300; echo
}

ensayo_tesoreria() {
    local src="${1:?ensayo-tesoreria <archivo .json>}"
    [ "$(cat "$ETC/rol" 2>/dev/null)" = explorador ] || die "la tesorería va solo en el nodo del explorador"
    [ -s "$ENSAYO/apertura" ] || die "primero el paso ensayo-encender"
    python3 - "$src" << 'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
assert d.get("schema") == "zoka-quantic-treasury-v1", "schema"
assert d.get("chain_id") == "zoka-quantic-mainnet", "chain_id"
labels = [w["label"] for w in d["wallets"]]
assert len(labels) == 3 and len(set(labels)) == 3, "tres billeteras distintas"
EOF
    install -o root -g "$USR" -m 0644 "$src" "$(tesoreria_ensayo)"
    escribir_unidad_ensayo
    systemctl restart zoka-mainnet-ensayo
    sleep 8
    echo "TESORERIA=instalada; SERVICIO=$(systemctl is-active zoka-mainnet-ensayo)"
}

ensayo_apagar() {
    systemctl stop zoka-mainnet-ensayo 2> /dev/null || true
    systemctl disable zoka-mainnet-ensayo > /dev/null 2>&1 || true
    [ -e "$ENSAYO_UNIT" ] && rm -f "$ENSAYO_UNIT"
    systemctl daemon-reload
    local f
    for f in "$ENSAYO"/authority/checkpoint-authority.key "$ENSAYO"/authority/checkpoint-authority-mldsa.key "$ETC/ensayo-authority.env"; do
        [ -e "$f" ] && shred -u "$f"
    done
    echo "SERVICIO=$(systemctl is-active zoka-mainnet-ensayo 2>/dev/null || true)"
    echo "CLAVE_ENSAYO=borrada"
    # La base del ensayo no la borra el kit: es una carpeta, se borra a mano.
    [ -d "$ENSAYO" ] && echo "QUEDA=$ENSAYO ($(du -sh "$ENSAYO" | cut -f1)): borrarla a mano cuando el ensayo termine"
    return 0
}

# --- El pool de la mainnet --------------------------------------------------

escribir_unidad_pool() {
    local fee_to="$1"
    cat > "$POOL_UNIT" << EOF
[Unit]
Description=Zoka Quantic Mainnet pool without custody (pool.zoka.network)
After=network-online.target zoka-mainnet.service
Wants=network-online.target

[Service]
User=$POOL_USR
Group=$POOL_USR
EnvironmentFile=$POOL_ENV
ExecStart=$BIN quantic-pq-node serve --network mainnet --db $POOL_DATA/db --identity $POOL_DATA/node.identity --api $POOL_API --public-api $POOL_PUBLIC_API --bind 0.0.0.0:$POOL_P2P --stratum $POOL_STRATUM --pool --pool-fee $POOL_FEE --pool-fee-to $fee_to --pool-stratum $POOL_STRATUM_NAME
Restart=always
RestartSec=15
KillSignal=SIGINT
TimeoutStopSec=30
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ReadWritePaths=$POOL_DATA
CPUWeight=50
MemoryHigh=1536M
MemoryMax=2560M
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
    endurecer zoka-pool-mainnet
    systemctl daemon-reload
}

pool() {
    local fee_to="${1:?pool <ZQKEY… de la billetera del pool>}"
    [ "$(cat "$ETC/rol" 2>/dev/null)" = semilla ] || die "el pool de la mainnet va en el VPS 2 (rol semilla)"
    [ -x "$BIN" ] || die "primero el paso preparar"
    # La dirección completa: anda sin el directorio de direcciones, y una con
    # código de cliente no sirve (un coinbase no lleva memo).
    "$BIN" quantic-pq-wallet parse-address --network mainnet --address "$fee_to" --json \
        | grep -q '"kind":"full"' || die "la comisión va a la ZQKEY… completa de la billetera del pool"
    systemctl is-active --quiet zoka-pool-mainnet && die "el pool de la mainnet ya anda: no se reescribe"
    puerto_libre tcp "${POOL_STRATUM##*:}" || die "el puerto ${POOL_STRATUM##*:}/tcp ya está en uso"
    puerto_libre tcp "${POOL_API##*:}" || die "el puerto ${POOL_API##*:}/tcp ya está en uso"
    puerto_libre tcp "${POOL_PUBLIC_API##*:}" || die "el puerto ${POOL_PUBLIC_API##*:}/tcp ya está en uso"
    puerto_libre udp "$POOL_P2P" || die "el puerto $POOL_P2P/udp ya está en uso"
    id -u "$POOL_USR" > /dev/null 2>&1 \
        || useradd --system --home-dir "$POOL_DATA" --create-home --shell /usr/sbin/nologin "$POOL_USR"
    install -d -o "$POOL_USR" -g "$POOL_USR" -m 0700 "$POOL_DATA"
    if [ ! -s "$POOL_ENV" ]; then
        (umask 077; printf 'ZOKA_PQ_PASSWORD=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$POOL_ENV")
    fi
    chmod 0600 "$POOL_ENV"
    chown root:root "$POOL_ENV"
    if [ ! -s "$POOL_DATA/node.identity" ]; then
        (set -a; . "$POOL_ENV"; set +a; runuser -u "$POOL_USR" -w ZOKA_PQ_PASSWORD -- \
            "$BIN" quantic-pq-node identity --network mainnet --identity "$POOL_DATA/node.identity" > /dev/null)
        chmod 0600 "$POOL_DATA/node.identity"
    fi
    ufw allow "${POOL_STRATUM##*:}/tcp" comment 'zoka pool mainnet stratum' > /dev/null
    escribir_unidad_pool "$fee_to"
    echo "POOL=escrito y apagado; Stratum $POOL_STRATUM_NAME, comisión $POOL_FEE %, API pública $POOL_PUBLIC_API"
}

pool_encender() {
    [ -s "$POOL_UNIT" ] || die "primero el paso pool"
    systemctl is-active --quiet zoka-mainnet || die "primero el paso encender: el pool baja la cadena de la semilla"
    systemctl enable --now zoka-pool-mainnet > /dev/null
    sleep 10
    echo "POOL=$(systemctl is-active zoka-pool-mainnet)"
    curl -s --max-time 10 "http://$POOL_API/pool/stats" | head -c 300; echo
}

estado() {
    echo "HOST=$(hostname)"
    [ -x "$BIN" ] && echo "VERSION=$("$BIN" --version)" || echo "VERSION=no instalado"
    echo "ROL=$(cat "$ETC/rol" 2>/dev/null || echo -)"
    echo "SERVICIO=$(systemctl is-active zoka-mainnet 2>/dev/null || true) / $(systemctl is-enabled zoka-mainnet 2>/dev/null || true)"
    echo "TUNEL=$(systemctl is-active zoka-mainnet-tunnel 2>/dev/null || true)"
    echo "POOL=$(systemctl is-active zoka-pool-mainnet 2>/dev/null || true) / $(systemctl is-enabled zoka-pool-mainnet 2>/dev/null || true)"
    echo "ENSAYO=$(systemctl is-active zoka-mainnet-ensayo 2>/dev/null || true) base $(base_ensayo) binario $("$(bin_ensayo)" --version 2>/dev/null || echo -)"
    clave_cifrada && echo "CLAVE=cifrada" || echo "CLAVE=no"
    [ -s "$ETC/semilla-publica.json" ] && echo "SEMILLA=$(cat "$ETC/semilla-publica.json")"
    [ -s "$ETC/onion" ] && echo "ONION=$(cat "$ETC/onion") tor $(systemctl is-active tor@default 2>/dev/null || true)"
    [ -d "$DATA/db" ] && echo "BASE=$(du -sh "$DATA/db" | cut -f1)"
    echo "MEMORIA=$(systemctl show zoka-mainnet -p MemoryCurrent --value 2>/dev/null)"
    echo "DISCO_LIBRE=$(df -h --output=avail / | tail -1 | tr -d ' ')"
    ufw status | grep -q "^$P2P_PORT/udp" && echo "UFW=$P2P_PORT/udp abierto" || echo "UFW=sin la regla"
    curl -s --max-time 5 "http://$API/status" | head -c 300; echo
}

paso="${1:-}"
shift || true
case "$paso" in
    preparar) preparar "$@" ;;
    clave) clave "$@" ;;
    tesoreria) tesoreria "$@" ;;
    tunel) tunel "$@" ;;
    encender) encender "$@" ;;
    estado) estado ;;
    onion) onion ;;
    pool) pool "$@" ;;
    pool-encender) pool_encender ;;
    ensayo-clave) ensayo_clave "$@" ;;
    ensayo-binario) ensayo_binario "$@" ;;
    ensayo-encender) ensayo_encender "$@" ;;
    ensayo-tesoreria) ensayo_tesoreria "$@" ;;
    ensayo-apagar) ensayo_apagar ;;
    *) die "paso: preparar | clave | tesoreria | tunel | encender | estado | onion | ensayo-clave | ensayo-encender | ensayo-tesoreria | ensayo-apagar" ;;
esac
