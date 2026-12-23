#!/usr/bin/env python3
"""Arma los dos archivos públicos de la ceremonia de la mainnet.

Solo partes públicas: las entradas que imprime `authority-keygen` y las claves
de vista completas de la tesorería. Nunca una clave privada ni una frase.

  # La autoridad: una entrada por máquina (el JSON que imprimió authority-keygen,
  # o el autoridad-publica.json que deja el kit en cada VPS).
  python scripts/mainnet-ceremonia.py autoridad pc.json vps1.json vps2.json
  python scripts/mainnet-ceremonia.py autoridad pc.json vps1.json vps2.json --escribir

  # La tesorería: las tres claves de vista completas (show-view-key, sin --incoming).
  python scripts/mainnet-ceremonia.py tesoreria --desarrollo zqview2… --liquidez zqview2… \
      --comunidad zqview2… --out tesoreria-mainnet.json

Sin --escribir, `autoridad` solo muestra lo que pondría. Con --escribir llena
crates/zoka-light/authority/quantic-mainnet.json (que tiene que estar vacío) y
deja las notas como están. Después: `cargo test -p zoka-light` y las pruebas
del nodo validan el archivo como lo van a leer el nodo, el teléfono y la web.
"""

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
AUTORIDAD = RAIZ / "crates" / "zoka-light" / "authority" / "quantic-mainnet.json"
CADENA = "zoka-quantic-mainnet"
HEX = re.compile(r"^[0-9a-f]+$")
# Las longitudes que exige el nodo: Ed25519 de 32 bytes y ML-DSA-65 de 1952.
ED25519_HEX = 64
MLDSA65_HEX = 3904
NOTAS_TESORERIA = {
    "Development": "2,500,000 ZOKA: 500,000 at launch, then 24 monthly steps of 83,333.33",
    "Liquidity": "1,500,000 ZOKA for markets on exchanges",
    "Community": "1,000,000 ZOKA for bug rewards, grants and contributors",
}


def falla(texto):
    print(f"ERROR: {texto}", file=sys.stderr)
    sys.exit(1)


def leer_entrada(ruta):
    """Una entrada de authority-keygen: el JSON suelto o dentro de una lista."""
    try:
        dato = json.loads(Path(ruta).read_text(encoding="utf-8-sig"))
    except (OSError, ValueError) as error:
        falla(f"{ruta}: no se pudo leer como JSON ({error})")
    if isinstance(dato, list):
        if len(dato) != 1:
            falla(f"{ruta}: tiene {len(dato)} entradas; va una por archivo")
        dato = dato[0]
    if not isinstance(dato, dict):
        falla(f"{ruta}: no es una entrada de authority-keygen")
    sobra = set(dato) - {"label", "ed25519", "mldsa65"}
    if sobra:
        falla(f"{ruta}: campos que no son públicos o no se esperan: {', '.join(sorted(sobra))}")
    entrada = {}
    for campo, largo in (("ed25519", ED25519_HEX), ("mldsa65", MLDSA65_HEX)):
        valor = str(dato.get(campo, "")).strip().lower()
        if len(valor) != largo or not HEX.match(valor):
            falla(f"{ruta}: {campo} tiene que ser hex de {largo} caracteres (tiene {len(valor)})")
        entrada[campo] = valor
    etiqueta = str(dato.get("label", "")).strip()
    if not etiqueta or len(etiqueta) > 64:
        falla(f"{ruta}: falta la etiqueta (label) o es muy larga")
    if etiqueta.lower().startswith("ensayo"):
        falla(f"{ruta}: la etiqueta «{etiqueta}» es de un ensayo, no de la ceremonia")
    return {"label": etiqueta, "ed25519": entrada["ed25519"], "mldsa65": entrada["mldsa65"]}


def autoridad(args):
    entradas = [leer_entrada(ruta) for ruta in args.entradas]
    for campo in ("label", "ed25519", "mldsa65"):
        valores = [e[campo] for e in entradas]
        if len(set(valores)) != len(valores):
            falla(f"hay dos entradas con el mismo {campo}")
    if not 1 <= args.umbral <= len(entradas):
        falla(f"el umbral {args.umbral} no entra en {len(entradas)} claves")
    actual = json.loads(AUTORIDAD.read_text(encoding="utf-8"))
    if actual.get("chain_id") != CADENA:
        falla(f"{AUTORIDAD} no es el de {CADENA}")
    if actual.get("keys"):
        falla(f"{AUTORIDAD} ya tiene claves; la ceremonia se hace una sola vez (las rotaciones van por altura)")
    nuevo = dict(actual)
    nuevo["threshold"] = args.umbral
    nuevo["keys"] = entradas
    texto = json.dumps(nuevo, indent=2, ensure_ascii=False) + "\n"
    print(f"{len(entradas)} claves, {args.umbral} de {len(entradas)}:")
    for e in entradas:
        print(f"  {e['label']:<12} ed25519 {e['ed25519'][:16]}…  ml-dsa {hashlib.sha256(e['mldsa65'].encode()).hexdigest()[:16]}…")
    print(f"sha256 del archivo: {hashlib.sha256(texto.encode()).hexdigest()}")
    if not args.escribir:
        print("Nada escrito. Repetilo con --escribir cuando las tres entradas estén bien.")
        return
    AUTORIDAD.write_text(texto, encoding="utf-8", newline="\n")
    print(f"Escrito {AUTORIDAD.relative_to(RAIZ)}. Ahora: cargo test -p zoka-light y las pruebas del nodo.")


def clave_de_vista(nombre, valor):
    valor = (valor or "").strip()
    if not valor.startswith("zqview2"):
        falla(f"{nombre}: tiene que ser una clave de vista completa de la mainnet (empieza con zqview2)")
    if "incoming" in valor.lower() or valor.startswith("zqivk"):
        falla(f"{nombre}: es una clave de entradas; la tesorería pide la completa (show-view-key sin --incoming)")
    if len(valor) < 120:
        falla(f"{nombre}: la clave parece cortada ({len(valor)} caracteres)")
    return valor


def tesoreria(args):
    billeteras = [
        ("Development", clave_de_vista("desarrollo", args.desarrollo)),
        ("Liquidity", clave_de_vista("liquidez", args.liquidez)),
        ("Community", clave_de_vista("comunidad", args.comunidad)),
    ]
    if len({clave for _, clave in billeteras}) != 3:
        falla("hay dos billeteras con la misma clave de vista")
    archivo = {
        "schema": "zoka-quantic-treasury-v1",
        "chain_id": CADENA,
        "wallets": [
            {"label": etiqueta, "view_key": clave, "note": NOTAS_TESORERIA[etiqueta]}
            for etiqueta, clave in billeteras
        ],
    }
    texto = json.dumps(archivo, indent=1, ensure_ascii=False) + "\n"
    salida = Path(args.out)
    if salida.exists():
        falla(f"{salida} ya existe; no se pisa")
    salida.write_text(texto, encoding="utf-8", newline="\n")
    print(f"Escrito {salida} (sha256 {hashlib.sha256(texto.encode()).hexdigest()[:16]}…).")
    print("El nodo del explorador lo valida al arrancar: kit de los VPS, paso «tesoreria».")


def main():
    # La consola de Windows no es UTF-8: sin esto los acentos salen rotos.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="paso", required=True)
    a = sub.add_parser("autoridad", help="arma el archivo de autoridad con las entradas públicas")
    a.add_argument("entradas", nargs="+", help="un JSON de authority-keygen por máquina")
    a.add_argument("--umbral", type=int, default=2, help="cuántas firmas hacen falta (2)")
    a.add_argument("--escribir", action="store_true", help="escribir el archivo compilado")
    t = sub.add_parser("tesoreria", help="arma el archivo de la tesorería con las tres claves de vista")
    t.add_argument("--desarrollo", required=True)
    t.add_argument("--liquidez", required=True)
    t.add_argument("--comunidad", required=True)
    t.add_argument("--out", required=True)
    args = parser.parse_args()
    autoridad(args) if args.paso == "autoridad" else tesoreria(args)


if __name__ == "__main__":
    main()
