#!/usr/bin/env python3
"""El génesis de Zoka Quantic Mainnet, el día del lanzamiento.

Mina el bloque 1 (el premine a la dirección fría) con el binario de este
árbol, fija su hash y la hora de apertura en src/economics.rs, el hash
también en crates/zoka-light/src/checkpoint.rs (los checkpoints de la mainnet
lo firman, y las billeteras livianas lo verifican con esa copia) y pasa el
manifiesto de la red a «active». No compila, no firma, no publica y no hace
commits: eso sigue a mano (docs/MAINNET-GENESIS.md).

    python scripts/mainnet-genesis.py --zoka target/release/zoka.exe --to ZQKEY... --opening "2027-02-15 18:00"

La apertura (hora UTC, o segundos Unix) es regla de consenso: ningún bloque
después del génesis puede tener una hora anterior, y la dificultad cuenta
desde el bloque 2. Va la hora anunciada, después de publicar las releases:
si se fija antes, el que mine el bloque 2 puede fecharlo en la apertura y la
red arranca con bloques baratos por el atraso.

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
UNSET_OPENING = "pub const QUANTIC_PQ_MAINNET_OPENING: Option<u64> = None;"
SET_OPENING = re.compile(r"pub const QUANTIC_PQ_MAINNET_OPENING: Option<u64> = Some\((\d+)\);")
# Más lejos que esto es casi seguro un error de tipeo en la fecha.
MAX_OPENING_DAYS = 30


def fail(message):
    print(f"ERROR: {message}", file=sys.stderr)
    sys.exit(1)


def opening_time(text):
    """La apertura en segundos Unix: «AAAA-MM-DD HH:MM» en UTC o un número."""
    text = text.strip()
    if text.isdigit():
        return int(text)
    for layout in ("%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"):
        try:
            when = datetime.datetime.strptime(text.removesuffix("Z").removesuffix(" UTC"), layout)
        except ValueError:
            continue
        return int(when.replace(tzinfo=datetime.timezone.utc).timestamp())
    fail(f"--opening {text!r}: usá «AAAA-MM-DD HH:MM» en UTC o segundos Unix")


def utc(seconds):
    return datetime.datetime.fromtimestamp(seconds, datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")


def main():
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zoka", required=True, help="zoka.exe compilado de este árbol, sin el génesis fijo")
    parser.add_argument("--to", required=True, help="dirección completa ZQKEY... (unos 1.760 caracteres) de la billetera fría del premine")
    parser.add_argument("--opening", required=True, help="hora de apertura de la red: «AAAA-MM-DD HH:MM» en UTC o segundos Unix (la anunciada, después de publicar)")
    parser.add_argument("--workdir", help="carpeta nueva para la base y el bloque (por omisión, mainnet-genesis-AAAAMMDD-HHMM)")
    parser.add_argument("--root", default=str(REPO), help="raíz del árbol a modificar (por omisión, este repositorio)")
    args = parser.parse_args()
    root = pathlib.Path(args.root).resolve()
    ECONOMICS = root / "src" / "economics.rs"
    MANIFEST = root / "docs" / "quantic-pq-mainnet-network.v1.json"
    AUTHORITY = root / "crates" / "zoka-light" / "authority" / "quantic-mainnet.json"
    LIGHT = root / "crates" / "zoka-light" / "src" / "checkpoint.rs"

    economics = ECONOMICS.read_text(encoding="utf-8")
    if SET.search(economics):
        fail(f"src/economics.rs ya fija el génesis de la mainnet ({SET.search(economics).group(1)})")
    if economics.count(UNSET) != 1:
        fail("no encuentro la línea de QUANTIC_PQ_MAINNET_GENESIS en src/economics.rs")
    if SET_OPENING.search(economics):
        fail(f"src/economics.rs ya fija la apertura de la mainnet ({SET_OPENING.search(economics).group(1)})")
    if economics.count(UNSET_OPENING) != 1:
        fail("no encuentro la línea de QUANTIC_PQ_MAINNET_OPENING en src/economics.rs")
    light = LIGHT.read_text(encoding="utf-8")
    if SET.search(light):
        fail(f"crates/zoka-light/src/checkpoint.rs ya fija el génesis de la mainnet ({SET.search(light).group(1)})")
    if light.count(UNSET) != 1:
        fail("no encuentro la línea de QUANTIC_PQ_MAINNET_GENESIS en crates/zoka-light/src/checkpoint.rs")
    if not args.to.startswith("ZQKEY") or len(args.to) < 1000:
        fail("--to tiene que ser la dirección completa ZQKEY... de la mainnet (no la ZQ... de 63 caracteres ni una de la testnet)")
    opening = opening_time(args.opening)
    now = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    if opening <= now:
        fail(f"la apertura ({utc(opening)}) ya pasó: tiene que ser la hora anunciada, después de publicar las releases")
    if opening > now + MAX_OPENING_DAYS * 86_400:
        fail(f"la apertura ({utc(opening)}) está a más de {MAX_OPENING_DAYS} días: revisá la fecha")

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
    if opening <= genesis["timestamp"]:
        fail(f"la apertura ({utc(opening)}) no es posterior al bloque 1 ({utc(genesis['timestamp'])})")
    genesis["opening"] = opening
    (workdir / "genesis.json").write_text(json.dumps(genesis, indent=2) + "\n", encoding="utf-8")

    ECONOMICS.write_text(
        economics.replace(UNSET, f'pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = Some("{block_hash}");').replace(
            UNSET_OPENING, f"pub const QUANTIC_PQ_MAINNET_OPENING: Option<u64> = Some({opening});"
        ),
        encoding="utf-8",
        newline="\n",
    )
    LIGHT.write_text(
        light.replace(UNSET, f'pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = Some("{block_hash}");'),
        encoding="utf-8",
        newline="\n",
    )
    manifest["status"] = "active"
    manifest["notes"] = [n for n in manifest.get("notes", []) if not n.startswith("Pre-genesis:")]
    manifest["notes"].insert(
        1,
        f"Genesis: block 1 ({block_hash}), mined {utc(genesis['timestamp'])}, carries the 5,000,000 ZOKA premine and is fixed in the binary.",
    )
    manifest["notes"].insert(
        2,
        f"Opening: {utc(opening)} (Unix {opening}). No block after the genesis is dated earlier, and the difficulty counts from block 2.",
    )
    MANIFEST.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")

    print(json.dumps({"hash": block_hash, "timestamp": genesis["timestamp"], "opening": opening, "block": str(block_file)}, indent=2))
    print(
        "\nListo. Fijados el hash y la apertura en src/economics.rs, el hash en crates/zoka-light/src/checkpoint.rs; el manifiesto pasó a active. Sigue (docs/MAINNET-GENESIS.md):\n"
        "  1. cargo build --release --features randomx,quantic-pq --bins\n"
        "  2. cargo test --release --features quantic-pq --lib -- --test-threads=1 quantic::\n"
        f"  3. zoka quantic-pq import-block --db <base nueva> --network mainnet --in {block_file}\n"
        "  4. commit, sumas firmadas (zoka release sign), releases, semillas, sitios y anuncio.\n"
        f"La red abre el {utc(opening)}: antes, los nodos no arman ni aceptan el bloque 2. Publicá todo antes de esa hora."
    )


if __name__ == "__main__":
    main()
