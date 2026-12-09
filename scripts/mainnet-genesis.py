#!/usr/bin/env python3
"""El génesis de Zoka Quantic Mainnet, el día del lanzamiento.

Mina el bloque 1 (el premine a la dirección fría) con el binario de este
árbol, fija su hash en src/economics.rs y pasa el manifiesto de la red a
«active». No compila, no firma, no publica y no hace commits: eso sigue a mano
(docs/MAINNET-GENESIS.md).

    python scripts/mainnet-genesis.py --zoka target/release/zoka.exe --to ZQKEY...

Se corre una sola vez. Si algo falla antes de fijar el hash, se vuelve a correr
con otra --workdir; una vez fijado, el génesis es ese y no hay otro.
"""

import argparse
import datetime
import json
import pathlib
import re
import subprocess
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
UNSET = "pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = None;"
SET = re.compile(r'pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = Some\("([0-9a-f]{64})"\);')


def fail(message):
    print(f"ERROR: {message}", file=sys.stderr)
    sys.exit(1)


def main():
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zoka", required=True, help="zoka.exe compilado de este árbol, sin el génesis fijo")
    parser.add_argument("--to", required=True, help="dirección completa ZQKEY... (unos 1.760 caracteres) de la billetera fría del premine")
    parser.add_argument("--workdir", help="carpeta nueva para la base y el bloque (por omisión, mainnet-genesis-AAAAMMDD-HHMM)")
    parser.add_argument("--root", default=str(REPO), help="raíz del árbol a modificar (por omisión, este repositorio)")
    args = parser.parse_args()
    root = pathlib.Path(args.root).resolve()
    ECONOMICS = root / "src" / "economics.rs"
    MANIFEST = root / "docs" / "quantic-pq-mainnet-network.v1.json"
    AUTHORITY = root / "crates" / "zoka-light" / "authority" / "quantic-mainnet.json"

    economics = ECONOMICS.read_text(encoding="utf-8")
    if SET.search(economics):
        fail(f"src/economics.rs ya fija el génesis de la mainnet ({SET.search(economics).group(1)})")
    if economics.count(UNSET) != 1:
        fail("no encuentro la línea de QUANTIC_PQ_MAINNET_GENESIS en src/economics.rs")
    if not args.to.startswith("ZQKEY") or len(args.to) < 1000:
        fail("--to tiene que ser la dirección completa ZQKEY... de la mainnet (no la ZQ... de 63 caracteres ni una de la testnet)")

    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    if manifest.get("status") != "pre-genesis":
        fail(f"el manifiesto de la mainnet dice status={manifest.get('status')!r}, no pre-genesis")
    if not manifest.get("seed_nodes"):
        fail("el manifiesto de la mainnet no tiene semillas: agregalas antes (etapa 4 de docs/HOJA-MAINNET.md)")
    authority = json.loads(AUTHORITY.read_text(encoding="utf-8"))
    if len(authority.get("keys", [])) < 2:
        fail("la autoridad de la mainnet necesita las claves de la ceremonia (al menos 2) en crates/zoka-light/authority/quantic-mainnet.json")

    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%d-%H%M")
    workdir = pathlib.Path(args.workdir or f"mainnet-genesis-{stamp}").resolve()
    if workdir.exists() and any(workdir.iterdir()):
        fail(f"{workdir} ya existe y no está vacía")
    workdir.mkdir(parents=True, exist_ok=True)
    block_file = workdir / "genesis-block.json"

    command = [
        args.zoka, "quantic-pq", "genesis",
        "--db", str(workdir / "db"),
        "--network", "mainnet",
        "--to", args.to,
        "--out", str(block_file),
    ]
    print("Minando el bloque 1 de la mainnet (RandomX, unos minutos)...", flush=True)
    result = subprocess.run(command, capture_output=True, text=True)
    if result.returncode != 0:
        fail(f"el comando genesis falló:\n{result.stderr or result.stdout}")
    output = result.stdout
    try:
        genesis = json.loads(output[output.index("{"):])
    except (ValueError, json.JSONDecodeError):
        fail(f"no entiendo la salida del comando genesis:\n{output}")
    block_hash = genesis.get("hash", "")
    if not re.fullmatch(r"[0-9a-f]{64}", block_hash) or genesis.get("height") != 1:
        fail(f"la salida no es la de un bloque 1: {genesis}")
    if genesis.get("chain_id") != "zoka-quantic-mainnet":
        fail(f"el bloque es de otra cadena: {genesis.get('chain_id')}")
    block = json.loads(block_file.read_text(encoding="utf-8"))
    if block["header"]["hash"] != block_hash:
        fail("el archivo del bloque no tiene el hash que imprimió el comando")
    (workdir / "genesis.json").write_text(json.dumps(genesis, indent=2) + "\n", encoding="utf-8")

    ECONOMICS.write_text(
        economics.replace(UNSET, f'pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = Some("{block_hash}");'),
        encoding="utf-8",
        newline="\n",
    )
    when = datetime.datetime.fromtimestamp(genesis["timestamp"], datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    manifest["status"] = "active"
    manifest["notes"] = [n for n in manifest.get("notes", []) if not n.startswith("Pre-genesis:")]
    manifest["notes"].insert(
        1,
        f"Genesis: block 1 ({block_hash}), mined {when}, carries the 5,000,000 ZKA premine and is fixed in the binary.",
    )
    MANIFEST.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")

    print(json.dumps({"hash": block_hash, "timestamp": genesis["timestamp"], "block": str(block_file)}, indent=2))
    print(
        "\nListo. Fijado en src/economics.rs y el manifiesto pasó a active. Sigue (docs/MAINNET-GENESIS.md):\n"
        "  1. cargo build --release --features randomx,quantic-pq --bins\n"
        "  2. cargo test --release --features quantic-pq --lib -- --test-threads=1 quantic::\n"
        f"  3. zoka quantic-pq import-block --db <base nueva> --network mainnet --in {block_file}\n"
        "  4. commit, sumas firmadas (zoka release sign), releases, semillas, sitios y anuncio.\n"
        "No mines el bloque 2 antes de abrir la red: la dificultad cuenta desde su hora."
    )


if __name__ == "__main__":
    main()
