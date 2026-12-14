#!/bin/bash
# Nodo de la prueba de carga (docs/PRUEBA-CARGA-2026-12-13.md): un nodo de la
# testnet aparte, con identidad propia y API en 127.0.0.1:9195, para no usar ni
# el de ZSilent (9140) ni la identidad de seed1. Corre en primer plano; se apaga
# con Ctrl+C o matando su proceso.
#
# Antes, una sola vez, copiar una base ya sincronizada (con ZSilent cerrado):
#   cp -r "$APPDATA/Zoka/.zoka/quantic-testnet-v3/node/db" "$ZOKA_CARGA_DIR/node/db"
# Sin esa copia el nodo baja la cadena entera, que lleva un buen rato.
#
# Uso: ZOKA_CARGA_DIR=<carpeta> scripts/prueba-carga/nodo-prueba.sh
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIR="${ZOKA_CARGA_DIR:-${TEMP:-/tmp}/zoka-carga}"
ZOKA="${ZOKA_BIN:-$REPO/target/release/zoka.exe}"
mkdir -p "$DIR/node"
[ -f "$DIR/node/clave-nodo.txt" ] || python -I -c "import secrets; print(secrets.token_hex(24))" > "$DIR/node/clave-nodo.txt"
export ZOKA_PQ_PASSWORD="$(cat "$DIR/node/clave-nodo.txt")"
# El nodo nunca pisa su descriptor: el de la corrida anterior va a un lado.
[ -f "$DIR/node/peer.json" ] && mv -f "$DIR/node/peer.json" "$DIR/node/peer.json.prev"
echo "=== $(date) arranque" >> "$DIR/node/node-errors.log"
exec "$ZOKA" quantic-pq-node serve --network testnet \
  --db "$DIR/node/db" --identity "$DIR/node/node.identity" --api 127.0.0.1:9195 \
  --descriptor-out "$DIR/node/peer.json" >> "$DIR/node/node.log" 2>> "$DIR/node/node-errors.log"
