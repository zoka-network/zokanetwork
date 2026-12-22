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
# Puertos propios (la testnet usa 4433/udp, 9180, 9181, 9190 y 9444).
API=127.0.0.1:9240
PUBLIC_API=127.0.0.1:9241
P2P_PORT=4435   # 4433 = semilla de la testnet; 4434 = pool de la testnet en el VPS 2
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
    return 1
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
ExecStart=/usr/bin/cloudflared tunnel --no-autoupdate --config /etc/cloudflared/mainnet.yml run
Restart=always
RestartSec=10
MemoryMax=512M
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
EOF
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

estado() {
    echo "HOST=$(hostname)"
    [ -x "$BIN" ] && echo "VERSION=$("$BIN" --version)" || echo "VERSION=no instalado"
    echo "ROL=$(cat "$ETC/rol" 2>/dev/null || echo -)"
    echo "SERVICIO=$(systemctl is-active zoka-mainnet 2>/dev/null || true) / $(systemctl is-enabled zoka-mainnet 2>/dev/null || true)"
    echo "TUNEL=$(systemctl is-active zoka-mainnet-tunnel 2>/dev/null || true)"
    clave_cifrada && echo "CLAVE=cifrada" || echo "CLAVE=no"
    [ -s "$ETC/semilla-publica.json" ] && echo "SEMILLA=$(cat "$ETC/semilla-publica.json")"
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
    *) die "paso: preparar | clave | tesoreria | tunel | encender | estado" ;;
esac
