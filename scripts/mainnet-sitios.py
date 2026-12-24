#!/usr/bin/env python3
"""Compila y publica la billetera web y ZokaScan de la mainnet.

Día L (docs/GUION-DIA-L.md): `compilar` en T0 + 10 min, con el génesis ya
fijado en este repo por mainnet-genesis.py; `publicar` en T0 + 3 h 15.

  python scripts/mainnet-sitios.py compilar --billetera <repo zokawallet> \
      --explorador <repo zokaexplorer> --salida <carpeta nueva>

  python scripts/mainnet-sitios.py publicar --salida <la misma carpeta> [--hacer]

Los nombres los eligió el usuario el 23/12: la billetera en app.zoka.network
y ZokaScan en explorer.zoka.network (los de la testnet no cambian). Son los
valores por omisión de --url-billetera y --url-explorador, y `publicar` ata
cada sitio al nombre con que se compiló si no se le dan dominios.

`compilar`:
- arma el WASM de la billetera desde este repo (wasm-pack) y lo copia a la
  billetera (`npm run update-wasm`: el cambio queda para el commit del día).
  Lleva adentro el génesis de crates/zoka-light, como el nodo y el teléfono;
- compila las dos en modo mainnet y las copia a <salida>/billetera y
  <salida>/explorador. Sin las funciones de Pages: la build de la mainnet de
  ZokaScan lee las páginas directo de su API;
- revisa lo compilado: el API de la mainnet en la CSP, el de la testnet en
  ningún lado de la CSP, no-transform en las páginas, el génesis en la
  billetera;
- deja <salida>/sitios.json con los commits y el SHA-256 de cada archivo.
Un ensayo antes del génesis da el suyo: --ensayo-genesis <hash del bloque 1>
y --ensayo-autoridad <archivo de autoridad del ensayo>.

`publicar` (sin --hacer solo muestra lo que haría):
- crea los proyectos de Pages que falten (zokawallet-mainnet y
  zokascan-mainnet) y sube cada carpeta;
- ata cada dominio: crea o corrige su CNAME con CLOUDFLARE_API_TOKEN (el
  token del proyecto maneja el DNS de zoka.network; el de zokascan.cc, no: si
  falta, dice qué registro crear a mano y espera) y lo agrega al proyecto con
  el acceso de `wrangler login`, el único con permiso de Pages. Para Pages,
  el token del entorno nunca se le pasa a wrangler;
- un dominio que ya está en otro proyecto se muda solo con --mudar: Pages no
  deja uno en dos proyectos, y entre sacarlo y que responda el nuevo pasa
  cerca de 1 minuto (medido el 23/12 con un dominio de prueba);
- espera a que cada dominio sirva exactamente el index.html compilado. Las
  páginas llevan Cache-Control no-transform, así que Cloudflare las sirve sin
  tocarlas y se pueden comparar byte por byte.
Pide CLOUDFLARE_ACCOUNT_ID en el entorno.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
LIGHT = RAIZ / "crates" / "zoka-light" / "src" / "checkpoint.rs"
WASM = RAIZ / "crates" / "zoka-pq-wallet-wasm"
GENESIS_FIJO = re.compile(r'pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = Some\("([0-9a-f]{64})"\);')
GENESIS_VACIO = "pub const QUANTIC_PQ_MAINNET_GENESIS: Option<&str> = None;"
HASH = re.compile(r"^[0-9a-f]{64}$")
URL = re.compile(r"^https://[a-z0-9.-]+(:\d+)?$")
DOMINIO = re.compile(r"^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}$")
API_TESTNET = "https://api.zokascan.cc"
# Los nombres de la mainnet, elegidos el 23/12.
NOMBRES = {"billetera": "https://app.zoka.network", "explorador": "https://explorer.zoka.network"}
CF = "https://api.cloudflare.com/client/v4"
PROYECTOS = {"billetera": "zokawallet-mainnet", "explorador": "zokascan-mainnet"}


def fallar(mensaje):
    print(f"error: {mensaje}", file=sys.stderr)
    sys.exit(1)


def correr(comando, cwd, env=None, capturar=False):
    """Un programa externo; npm y npx son .cmd en Windows."""
    ruta = shutil.which(comando[0])
    if not ruta:
        fallar(f"no encuentro {comando[0]} en el PATH")
    print(f"  $ {' '.join(comando)}   (en {cwd})")
    hecho = subprocess.run([ruta, *comando[1:]], cwd=cwd, env=env, text=True, capture_output=capturar)
    if hecho.returncode != 0:
        if capturar:
            print(hecho.stdout[-2000:], hecho.stderr[-2000:], file=sys.stderr)
        fallar(f"{comando[0]} terminó con {hecho.returncode}")
    return hecho.stdout if capturar else ""


def sha256(ruta):
    return hashlib.sha256(Path(ruta).read_bytes()).hexdigest()


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], text=True, capture_output=True, check=True).stdout.strip()


def commit_de(repo):
    sucio = git(repo, "status", "--porcelain", "--untracked-files=no")
    return git(repo, "rev-parse", "HEAD") + (" (con cambios sin commit)" if sucio else "")


def archivos(carpeta):
    base = Path(carpeta)
    return {p.relative_to(base).as_posix(): sha256(p) for p in sorted(base.rglob("*")) if p.is_file()}


def origen(url):
    partes = urllib.parse.urlsplit(url)
    return f"{partes.scheme}://{partes.netloc}"


# ---- compilar -------------------------------------------------------------


def genesis_del_repo():
    texto = LIGHT.read_text(encoding="utf-8")
    fijo = GENESIS_FIJO.search(texto)
    if fijo:
        return fijo.group(1)
    if GENESIS_VACIO in texto:
        fallar("el génesis no está fijado en crates/zoka-light: primero scripts/mainnet-genesis.py "
               "(o, para un ensayo, --ensayo-genesis y --ensayo-autoridad)")
    fallar("no encuentro la línea de QUANTIC_PQ_MAINNET_GENESIS en crates/zoka-light/src/checkpoint.rs")


def revisar_headers(carpeta, api, nombre):
    texto = (Path(carpeta) / "_headers").read_text(encoding="utf-8")
    csp = next((linea for linea in texto.splitlines() if "Content-Security-Policy:" in linea), "")
    conectar = re.search(r"connect-src ([^;]+)", csp)
    if not conectar or origen(api) not in conectar.group(1).split():
        fallar(f"{nombre}: la CSP no deja leer {origen(api)} ({conectar.group(1) if conectar else 'sin connect-src'})")
    if API_TESTNET in csp:
        fallar(f"{nombre}: la CSP todavía deja leer el API de la testnet")
    if "no-transform" not in texto:
        fallar(f"{nombre}: falta Cache-Control no-transform en _headers")


def revisar_bundle(carpeta, buscados, nombre):
    texto = "".join(p.read_text(encoding="utf-8", errors="replace") for p in (Path(carpeta) / "assets").glob("*.js"))
    for buscado in buscados:
        if buscado not in texto:
            fallar(f"{nombre}: el código compilado no trae {buscado}")


def compilar(args):
    for nombre, url in (("--url-billetera", args.url_billetera), ("--url-explorador", args.url_explorador), ("--api", args.api)):
        if not URL.match(url):
            fallar(f"{nombre} tiene que ser https://<dominio> sin ruta (es {url!r})")
    if bool(args.ensayo_genesis) != bool(args.ensayo_autoridad):
        fallar("un ensayo da los dos: --ensayo-genesis y --ensayo-autoridad")
    if args.ensayo_genesis:
        if not HASH.match(args.ensayo_genesis):
            fallar("--ensayo-genesis es el hash del bloque 1, 64 hex en minúsculas")
        if not Path(args.ensayo_autoridad).is_file():
            fallar(f"no existe {args.ensayo_autoridad}")
        if GENESIS_FIJO.search(LIGHT.read_text(encoding="utf-8")):
            fallar("este repo ya tiene el génesis de la mainnet: un ensayo no se compila con él")
        genesis = args.ensayo_genesis
    else:
        genesis = genesis_del_repo()
    billetera, explorador, salida = Path(args.billetera), Path(args.explorador), Path(args.salida)
    for repo, marca in ((billetera, "scripts/update-wasm.mjs"), (explorador, "functions/scan.js")):
        if not (repo / marca).is_file():
            fallar(f"{repo} no parece el repo que corresponde (no tiene {marca})")
    if salida.exists() and any(salida.iterdir()):
        fallar(f"{salida} tiene que ser una carpeta nueva o vacía")

    print(f"Génesis {genesis}{' (ensayo)' if args.ensayo_genesis else ''}; API {args.api}")
    print("1. WASM de la billetera desde este repo")
    correr(["wasm-pack", "build", "--release", "--target", "web", "--out-dir", "pkg", "--no-pack"], WASM)
    correr(["npm", "run", "update-wasm", "--", str(RAIZ)], billetera)

    base = {k: v for k, v in os.environ.items() if not k.startswith("VITE_") and k != "ZOKA_CHECKPOINT_AUTHORITY_FILE"}
    print("2. Billetera web")
    env = {**base, "VITE_ZOKA_NETWORK": "mainnet", "VITE_ZOKA_API": args.api,
           "VITE_ZOKA_EXPLORER": args.url_explorador, "VITE_ZOKA_CHECKPOINT_GENESIS": genesis}
    if args.ensayo_autoridad:
        env["ZOKA_CHECKPOINT_AUTHORITY_FILE"] = str(Path(args.ensayo_autoridad).resolve())
    correr(["npm", "run", "build"], billetera, env)
    shutil.copytree(billetera / "dist", salida / "billetera")

    print("3. ZokaScan")
    env = {**base, "VITE_ZOKA_NETWORK": "mainnet", "VITE_API_URL": args.api, "VITE_ZOKA_WALLET": args.url_billetera}
    correr(["npm", "run", "build"], explorador, env)
    shutil.copytree(explorador / "dist", salida / "explorador")

    print("4. Revisión de lo compilado")
    revisar_headers(salida / "billetera", args.api, "billetera")
    revisar_headers(salida / "explorador", args.api, "explorador")
    revisar_bundle(salida / "billetera", [args.api, args.url_explorador, genesis], "billetera")
    revisar_bundle(salida / "explorador", [args.api, args.url_billetera], "explorador")

    sitios = {
        "red": "mainnet",
        "ensayo": bool(args.ensayo_genesis),
        "api": args.api,
        "genesis": genesis,
        "nodo": commit_de(RAIZ),
        "sitios": {
            "billetera": {"url": args.url_billetera, "commit": commit_de(billetera), "archivos": archivos(salida / "billetera")},
            "explorador": {"url": args.url_explorador, "commit": commit_de(explorador), "archivos": archivos(salida / "explorador")},
        },
    }
    (salida / "sitios.json").write_text(json.dumps(sitios, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
    for nombre, sitio in sitios["sitios"].items():
        print(f"   {nombre}: {len(sitio['archivos'])} archivos, index.html {sitio['archivos']['index.html'][:16]}…, commit {sitio['commit'][:12]}")
    print(f"\nListo: {salida}. La billetera cambió src/wasm: va en el commit del día. Sigue: publicar.")


# ---- publicar -------------------------------------------------------------


class Cloudflare:
    """Dos accesos: el token del entorno para el DNS, el de wrangler para Pages."""

    def __init__(self, cuenta, token_dns, wrangler):
        self.cuenta = cuenta
        self.token_dns = token_dns
        self.wrangler = wrangler
        self._token_pages = None

    def env_wrangler(self):
        env = {k: v for k, v in os.environ.items() if k not in ("CLOUDFLARE_API_TOKEN", "CF_API_TOKEN")}
        return {**env, "CLOUDFLARE_ACCOUNT_ID": self.cuenta, "CI": "1", "WRANGLER_HIDE_BANNER": "true"}

    def token_pages(self):
        if self._token_pages is None:
            ruta = shutil.which(self.wrangler[0])
            hecho = subprocess.run([ruta, *self.wrangler[1:], "auth", "token"], text=True, capture_output=True, env=self.env_wrangler())
            token = hecho.stdout.strip().splitlines()[-1].strip() if hecho.stdout.strip() else ""
            if hecho.returncode != 0 or not re.fullmatch(r"[A-Za-z0-9_.-]{20,}", token):
                fallar("no consigo el acceso de wrangler: `npx wrangler login` con la cuenta de Zoka")
            self._token_pages = token
        return self._token_pages

    def pedir(self, metodo, ruta, token, cuerpo=None, tolerar=()):
        datos = json.dumps(cuerpo).encode() if cuerpo is not None else None
        pedido = urllib.request.Request(CF + ruta, data=datos, method=metodo)
        pedido.add_header("Authorization", f"Bearer {token}")
        pedido.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(pedido, timeout=30) as respuesta:
                return json.loads(respuesta.read())
        except urllib.error.HTTPError as error:
            texto = error.read().decode(errors="replace")
            try:
                errores = json.loads(texto).get("errors", [])
            except ValueError:
                errores = [{"message": texto[:200]}]
            codigos = {e.get("code") for e in errores}
            if error.code in tolerar or codigos & set(tolerar):
                return {"success": False, "errors": errores, "status": error.code}
            fallar(f"{metodo} {ruta}: {error.code} {errores}")

    def pages(self, metodo, ruta, cuerpo=None, tolerar=()):
        return self.pedir(metodo, f"/accounts/{self.cuenta}/pages/projects{ruta}", self.token_pages(), cuerpo, tolerar)

    def proyectos(self):
        lista, pagina = [], 1
        while True:
            r = self.pages("GET", f"?page={pagina}")
            lista += r["result"]
            if pagina >= (r.get("result_info") or {}).get("total_pages", 1):
                break
            pagina += 1
        return {p["name"]: list(p.get("domains", [])) for p in lista}

    def zona(self, dominio):
        partes = dominio.split(".")
        for i in range(len(partes) - 1):
            nombre = ".".join(partes[i:])
            r = self.pedir("GET", f"/zones?name={nombre}", self.token_pages())
            if r.get("result"):
                return r["result"][0]["id"], nombre
        fallar(f"{dominio} no está en ninguna zona de la cuenta")

    def registro(self, zona, dominio):
        """El registro del dominio, o None; "sin permiso" si el token no maneja esa zona."""
        if not self.token_dns:
            return "sin permiso"
        r = self.pedir("GET", f"/zones/{zona}/dns_records?name={dominio}", self.token_dns, tolerar=(403, 9109, 10000))
        if not r.get("success", True) and r.get("errors"):
            return "sin permiso"
        registros = r.get("result", [])
        otros = [x for x in registros if x["type"] not in ("CNAME",)]
        if otros:
            fallar(f"{dominio} tiene registros {[x['type'] for x in otros]}: un dominio de Pages lleva solo su CNAME")
        return registros[0] if registros else None


def plan_y_hacer(args):
    cuenta = os.environ.get("CLOUDFLARE_ACCOUNT_ID", "").strip()
    if not re.fullmatch(r"[0-9a-f]{32}", cuenta):
        fallar("falta CLOUDFLARE_ACCOUNT_ID en el entorno")
    salida = Path(args.salida)
    sitios = json.loads((salida / "sitios.json").read_text(encoding="utf-8"))
    dados = {"billetera": args.dominio_billetera, "explorador": args.dominio_explorador}
    if sitios.get("ensayo") and not all(dados.values()):
        # Que un ensayo nunca termine en los nombres de la mainnet por olvido.
        fallar("una salida de ensayo se publica solo en dominios dados a mano: --dominio-billetera y --dominio-explorador")
    dominios = {n: d or [urllib.parse.urlsplit(sitios["sitios"][n]["url"]).hostname] for n, d in dados.items()}
    proyectos = {"billetera": args.proyecto_billetera, "explorador": args.proyecto_explorador}
    for nombre, lista in dominios.items():
        for dominio in lista:
            if not DOMINIO.match(dominio):
                fallar(f"dominio inválido: {dominio!r}")
        url = sitios["sitios"][nombre]["url"]
        if lista and urllib.parse.urlsplit(url).hostname not in lista:
            fallar(f"{nombre} se compiló para {url}: ese dominio tiene que estar entre los que se atan ({', '.join(lista)})")
    if sitios.get("ensayo") and args.hacer and not args.permitir_ensayo:
        fallar("esta salida es de un ensayo: publicarla pide --permitir-ensayo")
    wrangler = ["npx", "--prefix", args.wrangler_dir, "wrangler"] if args.wrangler_dir else ["npx", "wrangler"]
    cf = Cloudflare(cuenta, os.environ.get("CLOUDFLARE_API_TOKEN", "").strip(), wrangler)

    existentes = cf.proyectos()
    dueño = {d: p for p, ds in existentes.items() for d in ds}
    pasos = []
    for nombre in ("billetera", "explorador"):
        proyecto = proyectos[nombre]
        carpeta = salida / nombre
        if proyecto not in existentes:
            pasos.append(("crear", nombre, proyecto, None))
        pasos.append(("subir", nombre, proyecto, carpeta))
        for dominio in dominios[nombre]:
            actual = dueño.get(dominio)
            if actual and actual != proyecto:
                if not args.mudar:
                    fallar(f"{dominio} está en el proyecto {actual}: moverlo a {proyecto} pide --mudar")
                pasos.append(("sacar", nombre, actual, dominio))
            zona, apex = cf.zona(dominio)
            registro = cf.registro(zona, dominio)
            destino = f"{proyecto}.pages.dev"
            if registro == "sin permiso":
                pasos.append(("dns-a-mano", nombre, destino, dominio))
            elif registro is None:
                pasos.append(("dns-crear", nombre, destino, (zona, dominio)))
            elif registro["content"] != destino or not registro.get("proxied"):
                pasos.append(("dns-cambiar", nombre, destino, (zona, dominio, registro["id"], registro["content"])))
            if actual != proyecto:
                pasos.append(("atar", nombre, proyecto, dominio))
            pasos.append(("esperar", nombre, proyecto, dominio))

    print("Plan:")
    for paso in pasos:
        print(f"  - {paso[1]}: {describir(*paso)}")
    if not args.hacer:
        print("\nSin --hacer no se cambió nada.")
        return

    for paso, nombre, objetivo, dato in pasos:
        if paso == "crear":
            correr([*wrangler, "pages", "project", "create", objetivo, "--production-branch", "main", "--force"], str(salida), cf.env_wrangler())
        elif paso == "subir":
            commit = sitios["sitios"][nombre]["commit"].split()[0]
            correr([*wrangler, "pages", "deploy", str(dato), "--project-name", objetivo, "--branch", "main",
                    "--commit-hash", commit, "--commit-dirty=true"], str(dato), cf.env_wrangler())
        elif paso == "sacar":
            print(f"  sacar {dato} de {objetivo}")
            cf.pages("DELETE", f"/{objetivo}/domains/{dato}")
        elif paso == "dns-a-mano":
            print(f"\n  >> Crear en el panel de Cloudflare: CNAME {dato} -> {objetivo}, con proxy. Espero a que aparezca.\n")
        elif paso == "dns-crear":
            zona, dominio = dato
            print(f"  CNAME {dominio} -> {objetivo}")
            cf.pedir("POST", f"/zones/{zona}/dns_records", cf.token_dns,
                     {"type": "CNAME", "name": dominio, "content": objetivo, "proxied": True, "ttl": 1})
        elif paso == "dns-cambiar":
            zona, dominio, rid, viejo = dato
            print(f"  CNAME {dominio}: {viejo} -> {objetivo}")
            cf.pedir("PATCH", f"/zones/{zona}/dns_records/{rid}", cf.token_dns, {"content": objetivo, "proxied": True})
        elif paso == "atar":
            print(f"  atar {dato} a {objetivo}")
            cf.pages("POST", f"/{objetivo}/domains", {"name": dato})
        elif paso == "esperar":
            esperar(cf, objetivo, dato, sitios["sitios"][nombre]["archivos"]["index.html"], args.espera)
    print("\nListo: los dominios sirven lo compilado.")


def describir(paso, nombre, objetivo, dato):
    if paso == "crear":
        return f"crear el proyecto de Pages {objetivo}"
    if paso == "subir":
        return f"subir {dato} a {objetivo}"
    if paso == "sacar":
        return f"sacar {dato} del proyecto {objetivo} (deja de responder cerca de 1 minuto)"
    if paso == "dns-a-mano":
        return f"el token no maneja la zona de {dato}: crear a mano CNAME {dato} -> {objetivo}, con proxy"
    if paso == "dns-crear":
        return f"crear el CNAME {dato[1]} -> {objetivo}, con proxy"
    if paso == "dns-cambiar":
        return f"cambiar el CNAME {dato[1]} de {dato[3]} a {objetivo}, con proxy"
    if paso == "atar":
        return f"atar {dato} al proyecto {objetivo}"
    return f"esperar a que {dato} sirva el index.html compilado"


def esperar(cf, proyecto, dominio, esperado, minutos):
    inicio = time.time()
    estado = ""
    while time.time() - inicio < minutos * 60:
        try:
            pedido = urllib.request.Request(f"https://{dominio}/", headers={"User-Agent": "zoka-mainnet-sitios", "Accept-Encoding": "identity"})
            with urllib.request.urlopen(pedido, timeout=10) as respuesta:
                cuerpo = respuesta.read()
            if hashlib.sha256(cuerpo).hexdigest() == esperado:
                r = cf.pages("GET", f"/{proyecto}/domains/{dominio}", tolerar=(404,))
                estado = (r.get("result") or {}).get("status", "?")
                print(f"  {dominio}: sirve lo compilado a los {int(time.time() - inicio)} s (Pages: {estado})")
                return
        except (urllib.error.URLError, TimeoutError, ConnectionError):
            pass
        time.sleep(10)
    fallar(f"{dominio} no sirvió lo compilado en {minutos} minutos")


def main():
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            # line_buffering: lo que imprime el script sale en orden con lo de npm y wrangler.
            stream.reconfigure(encoding="utf-8", errors="replace", line_buffering=True)
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="paso", required=True)
    c = sub.add_parser("compilar", help="WASM con el génesis, las dos webs en modo mainnet y su revisión")
    c.add_argument("--billetera", required=True, help="repo zokawallet")
    c.add_argument("--explorador", required=True, help="repo zokaexplorer")
    c.add_argument("--url-billetera", default=NOMBRES["billetera"])
    c.add_argument("--url-explorador", default=NOMBRES["explorador"])
    c.add_argument("--api", default="https://api.zoka.network")
    c.add_argument("--salida", required=True, help="carpeta nueva para lo compilado")
    c.add_argument("--ensayo-genesis", help="solo para un ensayo: el hash de su bloque 1")
    c.add_argument("--ensayo-autoridad", help="solo para un ensayo: su archivo de autoridad")
    p = sub.add_parser("publicar", help="proyectos de Pages, subida, DNS y dominios")
    p.add_argument("--salida", required=True)
    p.add_argument("--dominio-billetera", action="append", help="se puede repetir; si no, el nombre con que se compiló")
    p.add_argument("--dominio-explorador", action="append", help="se puede repetir; si no, el nombre con que se compiló")
    p.add_argument("--proyecto-billetera", default=PROYECTOS["billetera"])
    p.add_argument("--proyecto-explorador", default=PROYECTOS["explorador"])
    p.add_argument("--mudar", action="store_true", help="mover un dominio que está en otro proyecto")
    p.add_argument("--hacer", action="store_true", help="sin esto, solo muestra el plan")
    p.add_argument("--permitir-ensayo", action="store_true", help="publicar una salida de ensayo (solo pruebas)")
    p.add_argument("--wrangler-dir", help="carpeta con wrangler en node_modules (si no, npx wrangler)")
    p.add_argument("--espera", type=int, default=20, help="minutos de espera por dominio")
    args = parser.parse_args()
    compilar(args) if args.paso == "compilar" else plan_y_hacer(args)


if __name__ == "__main__":
    main()
