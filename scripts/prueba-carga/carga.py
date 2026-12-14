"""Prueba de carga de la testnet: pagos en paralelo y cómo sale el mempool.

Uso:
  python -I carga.py saldos                 # saldo de las 32 billeteras
  python -I carga.py arbol RONDA            # ronda 1..5 del fondeo en árbol
  python -I carga.py rafaga [MONTO] [PARALELO]   # todas pagan a la siguiente

Cada pago corre `zoka quantic-pq-wallet send` (prueba STARK + envío al nodo
local). Un hilo mira el mempool y la altura del nodo local cada segundo y el
del VPS cada 5 s. Al final espera a que cada pago entre en un bloque y deja
todo en resultados/<modo>-<hora>.json.

Datos: ZOKA_CARGA_DIR (por omisión %TEMP%/zoka-carga), con w/ (las billeteras
de prueba, creadas con `crear`), clave-wallets.txt y resultados/. El nodo de
prueba va aparte (ver docs/PRUEBA-CARGA-2026-12-13.md) y su API en
ZOKA_CARGA_API (por omisión http://127.0.0.1:9195). El binario: ZOKA_BIN (por
omisión target/release/zoka.exe del repo).

  python -I carga.py crear [CANTIDAD]       # fuente + w01..w(CANTIDAD-1), 32 por omisión
"""
import concurrent.futures as cf
import json
import os
import subprocess
import sys
import threading
import time
import urllib.request

import tempfile

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HERE = os.environ.get("ZOKA_CARGA_DIR") or os.path.join(tempfile.gettempdir(), "zoka-carga")
ZOKA = os.environ.get("ZOKA_BIN") or os.path.join(REPO, "target", "release", "zoka.exe")
LOCAL = os.environ.get("ZOKA_CARGA_API") or "http://127.0.0.1:9195"
VPS = "https://api.zokascan.cc"
# Otro nodo para ver la propagación, por ejemplo el de ZSilent donde mina
# XMRig: ZOKA_CARGA_OTRO=http://127.0.0.1:9140 (solo lee /status, cada 3 s).
OTRO = os.environ.get("ZOKA_CARGA_OTRO")
WDIR = os.path.join(HERE, "w")


def names():
    """fuente, w01, w02… según las billeteras creadas (32 si todavía no hay)."""
    folder = os.path.join(WDIR, "wallets")
    found = sorted(f[:-5] for f in os.listdir(folder) if f.startswith("w") and f.endswith(".json")) if os.path.isdir(folder) else []
    return ["fuente"] + (found or [f"w{i:02d}" for i in range(1, 32)])


NAMES = names()
ATOMS = 1_000_000
FEE = 200  # dos entradas


def env():
    e = dict(os.environ)
    e["ZW"] = open(os.path.join(HERE, "clave-wallets.txt")).read().strip()
    return e


def full_address(name):
    return json.load(open(os.path.join(WDIR, f"{name}.new.json")))["address"]


def get(url, timeout=5):
    req = urllib.request.Request(url, headers={"User-Agent": "zoka-load-test"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.load(r)


def wallet(cmd, name, extra=(), timeout=900):
    args = [ZOKA, "quantic-pq-wallet", cmd, "--network", "testnet", "--dir", WDIR,
            "--name", name, "--password-env", "ZW", "--api", LOCAL, "--json", *extra]
    p = subprocess.run(args, capture_output=True, text=True, env=env(), timeout=timeout)
    out = (p.stdout + p.stderr).strip()
    line = next((l for l in reversed(out.splitlines()) if l.strip().startswith("{")), None)
    try:
        return p.returncode, json.loads(line) if line else {"raw": out}
    except json.JSONDecodeError:
        return p.returncode, {"raw": out}


def balance(name):
    _, d = wallet("balance", name)
    return d


class Watcher(threading.Thread):
    """Altura y mempool del nodo local (1 s), del VPS (5 s) y de OTRO (3 s)."""

    def __init__(self):
        super().__init__(daemon=True)
        self.samples, self.stop, self.t0 = [], threading.Event(), time.time()

    def run(self):
        n = 0
        while not self.stop.is_set():
            row = {"t": round(time.time() - self.t0, 1)}
            try:
                s = get(LOCAL + "/status", 3)
                row.update(h=s["height"], mp=s.get("mempool_transactions"))
            except Exception as exc:  # noqa: BLE001
                row["local_error"] = str(exc)[:80]
            if OTRO and n % 3 == 0:
                try:
                    o = get(OTRO + "/status", 3)
                    row.update(otro_h=o["height"], otro_mp=o.get("mempool_transactions"))
                except Exception as exc:  # noqa: BLE001
                    row["otro_error"] = str(exc)[:80]
            if n % 5 == 0:
                try:
                    v = get(VPS + "/status", 5)
                    row.update(vps_h=v["height"], vps_mp=v.get("mempool_transactions"))
                except Exception as exc:  # noqa: BLE001
                    row["vps_error"] = str(exc)[:80]
            self.samples.append(row)
            n += 1
            self.stop.wait(1)


def run_payments(pairs, parallel, label):
    """pairs: [(de, a, atoms)]. Devuelve el registro de cada pago."""
    watcher = Watcher()
    watcher.start()
    t0 = watcher.t0
    records = []

    def one(pair):
        src, dst, atoms = pair
        start = time.time()
        amount = f"{atoms / ATOMS:.6f}"
        code, d = wallet("send", src, ["--to", full_address(dst), "--amount", amount])
        end = time.time()
        rec = {"de": src, "a": dst, "zka": amount, "inicio": round(start - t0, 1),
               "en_mempool": round(end - t0, 1), "prueba_y_envio_s": round(end - start, 1),
               "ok": code == 0, "txid": d.get("txid") or (d.get("transaction") or {}).get("txid")}
        if code != 0:
            rec["error"] = (d.get("error") or d.get("raw") or "")[:300]
        print(f"  {src} -> {dst}: {'ok' if rec['ok'] else 'FALLÓ'} en {rec['prueba_y_envio_s']} s"
              f" {rec.get('txid', '')[:12] if rec.get('txid') else rec.get('error', '')[:120]}", flush=True)
        return rec

    print(f"{label}: {len(pairs)} pagos, de a {parallel} en paralelo", flush=True)
    with cf.ThreadPoolExecutor(max_workers=parallel) as pool:
        records = list(pool.map(one, pairs))
    sent_at = time.time()
    print(f"todos enviados en {round(sent_at - t0, 1)} s; espero los bloques", flush=True)

    pending = {r["txid"]: r for r in records if r["ok"] and r["txid"]}
    deadline = time.time() + 45 * 60
    while pending and time.time() < deadline:
        for txid, r in list(pending.items()):
            try:
                s = get(f"{LOCAL}/transactions/{txid}", 5)
            except Exception:  # noqa: BLE001
                continue
            if s.get("height") or s.get("block_height"):
                r["bloque"] = s.get("height") or s.get("block_height")
                r["minado"] = round(time.time() - t0, 1)
                del pending[txid]
                print(f"  {txid[:12]} en el bloque {r['bloque']} a los {r['minado']} s"
                      f" ({len(pending)} faltan)", flush=True)
        time.sleep(3)
    watcher.stop.set()
    watcher.join(3)
    os.makedirs(os.path.join(HERE, "resultados"), exist_ok=True)
    out = os.path.join(HERE, "resultados", f"{label}-{time.strftime('%H%M%S')}.json")
    json.dump({"pagos": records, "muestras": watcher.samples}, open(out, "w"), indent=1)
    summary(records, watcher.samples)
    print("registro:", out)
    return records


def summary(records, samples):
    ok = [r for r in records if r["ok"]]
    print(f"\nResumen: {len(ok)} de {len(records)} pagos enviados")
    if ok:
        proofs = sorted(r["prueba_y_envio_s"] for r in ok)
        print(f"  prueba + envío: mín {proofs[0]} s, mediana {proofs[len(proofs)//2]} s, máx {proofs[-1]} s")
    by_block = {}
    for r in ok:
        if "bloque" in r:
            by_block.setdefault(r["bloque"], []).append(r)
    for h in sorted(by_block):
        rs = by_block[h]
        waits = sorted(r["minado"] - r["en_mempool"] for r in rs)
        print(f"  bloque {h}: {len(rs)} pagos; espera en el mempool {round(waits[0])}–{round(waits[-1])} s")
    lost = [r for r in ok if "bloque" not in r]
    if lost:
        print(f"  {len(lost)} pagos todavía sin bloque")
    peak = max((s.get("mp") or 0 for s in samples), default=0)
    vpeak = max((s.get("vps_mp") or 0 for s in samples), default=0)
    print(f"  mempool máximo: nodo local {peak}, VPS {vpeak}")


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "saldos"
    if mode == "crear":
        import secrets
        count = int(sys.argv[2]) if len(sys.argv) > 2 else 32
        os.makedirs(WDIR, exist_ok=True)
        key = os.path.join(HERE, "clave-wallets.txt")
        if not os.path.exists(key):
            open(key, "w").write(secrets.token_hex(24) + "\n")
        for name in ["fuente"] + [f"w{i:02d}" for i in range(1, count)]:
            if os.path.exists(os.path.join(WDIR, f"{name}.new.json")):
                continue
            p = subprocess.run([ZOKA, "quantic-pq-wallet", "new", "--network", "testnet", "--dir", WDIR,
                                "--name", name, "--password-env", "ZW", "--json"],
                               capture_output=True, text=True, env=env())
            open(os.path.join(WDIR, f"{name}.new.json"), "w").write(p.stdout)
        code, d = wallet("publish-address", "fuente")
        print("fuente:", d.get("short_address"), "(pedí ZKA a esta dirección)")
        return
    if mode == "saldos":
        for n in NAMES:
            d = balance(n)
            pending = d.get("pending_payments") or []
            print(n, d.get("spendable"),
                  f"{len(pending)} pendiente(s) hasta {[p['expiry_height'] for p in pending]}" if pending
                  else ("pendiente" if d.get("pending_payment") else ""),
                  d.get("sync_error") or d.get("error") or "", flush=True)
        return
    if mode == "arbol":
        r = int(sys.argv[2])
        width = 2 ** (r - 1)
        pairs = []
        for i in range(width):
            src, dst = NAMES[i], NAMES[i + width]
            d = balance(src)
            atoms = int(d.get("max_sendable_atoms") or 0)
            if atoms <= 2 * FEE:
                print(f"{src} no tiene saldo para gastar ({d.get('spendable')}); espero")
                return
            pairs.append((src, dst, atoms // 2))
        run_payments(pairs, min(len(pairs), 4), f"arbol{r}")
        return
    if mode == "rafaga":
        amount = int(float(sys.argv[2]) * ATOMS) if len(sys.argv) > 2 else 10_000
        parallel = int(sys.argv[3]) if len(sys.argv) > 3 else 4
        pairs = [(NAMES[i], NAMES[(i + 1) % len(NAMES)], amount) for i in range(len(NAMES))]
        run_payments(pairs, parallel, "rafaga")
        return
    sys.exit(__doc__)


if __name__ == "__main__":
    main()
