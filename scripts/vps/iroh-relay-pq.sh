#!/usr/bin/env bash
# iroh-relay 1.3.0 con TLS híbrido postcuántico (X25519MLKEM768) para relay1 y
# relay2.zoka.network. Se corre como root en el VPS.
#
#   bash iroh-relay-pq.sh compilar          baja el crate, lo cambia y compila
#   bash iroh-relay-pq.sh instalar <binario> <sha256>
#
# Por qué: el binario de iroh-relay arma su TLS (el HTTPS del 443 y el QUIC del
# 7842) con el proveedor `ring` de rustls, que no trae ML-KEM, así que solo
# negocia X25519. Los nodos de Zoka ya ofrecen X25519MLKEM768 primero también
# hacia los relays (src/network/pq_tls.rs). El cambio son dos líneas de
# src/main.rs del relay: el proveedor pasa a aws-lc-rs, con el grupo híbrido
# primero y los clásicos detrás, para los clientes que no lo traen. Nada más
# del relay cambia. Lo que viaja por el relay ya iba cifrado de punta a punta
# por el QUIC postcuántico de iroh; esto protege además quién se conecta al
# relay y cuándo.
#
# `compilar` deja todo en /root/iroh-relay-pq-1.3.0 y compila con baja
# prioridad, para no frenar a los nodos. `instalar` guarda el binario anterior
# con otro nombre, reinicia el servicio y comprueba que quede andando; no toca
# la configuración (/etc/iroh-relay/config.toml) ni los certificados.
set -euo pipefail

VER=1.3.0
CRATE_SHA=ee116a8233f84980574bb8d11e4517503080cd2c3605bafca04ee9c35d708bd9
WORK=/root/iroh-relay-pq-$VER
CARGO=${CARGO:-/root/.cargo/bin/cargo}

die() { echo "error: $*" >&2; exit 1; }

compilar() {
    [ -x "$CARGO" ] || die "falta cargo en $CARGO"
    install -d -m 0700 "$WORK"
    cd "$WORK"
    [ -s "iroh-relay-$VER.crate" ] ||
        curl -fsSL -o "iroh-relay-$VER.crate" "https://static.crates.io/crates/iroh-relay/iroh-relay-$VER.crate"
    echo "$CRATE_SHA  iroh-relay-$VER.crate" | sha256sum -c - > /dev/null || die "el crate no tiene el hash de crates.io"
    # Se extrae siempre encima: main.rs vuelve al original antes de cambiarlo.
    tar -xzf "iroh-relay-$VER.crate"
    cd "iroh-relay-$VER"
    [ "$(grep -c 'rustls::crypto::ring::default_provider()' src/main.rs)" = 2 ] ||
        die "src/main.rs no es el que se esperaba (dos usos de ring::default_provider)"
    sed -i 's/rustls::crypto::ring::default_provider()/zoka_pq_provider()/' src/main.rs
    cat >> src/main.rs << 'EOF'

/// Zoka: the relay's TLS (HTTPS and QUIC address discovery) on aws-lc-rs, with
/// the hybrid post-quantum group X25519MLKEM768 first and the classical groups
/// after it, for clients that do not offer the hybrid one.
fn zoka_pq_provider() -> rustls::crypto::CryptoProvider {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider
        .kx_groups
        .retain(|g| rustls::crypto::SupportedKxGroup::name(*g) != rustls::NamedGroup::X25519MLKEM768);
    provider.kx_groups.insert(0, rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768);
    provider
}
EOF
    systemd-run --quiet --scope -p CPUWeight=20 -p MemoryMax=3G \
        nice -n 19 "$CARGO" build --release --locked --features server,tls-aws-lc-rs -j 2
    local bin="$WORK/iroh-relay-$VER/target/release/iroh-relay"
    "$bin" --help > /dev/null
    echo "BINARIO=$bin"
    echo "SHA256=$(sha256sum "$bin" | cut -d' ' -f1)"
}

instalar() {
    local binary="${1:?instalar <binario> <sha256>}" sha="${2:?}"
    echo "$sha  $binary" | sha256sum -c - > /dev/null || die "el binario no tiene ese hash"
    chmod 0755 "$binary"
    "$binary" --help > /dev/null
    [ -e /usr/local/bin/iroh-relay ] || die "no hay un relay instalado: usar scripts/vps-relay-instalar.sh"
    cp -a /usr/local/bin/iroh-relay "/usr/local/bin/iroh-relay.antes-pq-$(date +%Y%m%d%H%M%S)"
    install -m 0755 "$binary" /usr/local/bin/iroh-relay
    systemctl restart iroh-relay
    sleep 5
    systemctl is-active --quiet iroh-relay || {
        journalctl -u iroh-relay -n 20 --no-pager
        die "iroh-relay no quedó andando: volver al binario .antes-pq-*"
    }
    echo "INSTALADO=$(sha256sum /usr/local/bin/iroh-relay | cut -d' ' -f1)"
}

case "${1:-}" in
    compilar) compilar ;;
    instalar) shift; instalar "$@" ;;
    *) die "uso: iroh-relay-pq.sh compilar | instalar <binario> <sha256>" ;;
esac
