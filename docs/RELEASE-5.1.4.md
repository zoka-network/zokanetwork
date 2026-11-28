# Nodo y minero 5.1.2, ZSilent 5.1.4: ayuda al día, Defender y minería antes del login

**Publicada el 28/11/2026.** No es una actualización de red: la 5.1.2 funciona
con los nodos 5.1.0 y 5.1.1, y la cadena y el consenso no cambian.

## Publicado

| Qué | Estado |
| --- | --- |
| Releases en GitHub | zokanetwork `v5.1.2` y zsilent-core `v5.1.4`, Latest, con `SHA256SUMS.txt` y `.sig`; bajadas de vuelta, hashes y firmas OK. La 5.1.1 y ZSilent 5.1.3 quedaron marcadas «Superseded» |
| `main` y etiquetas | GitHub y GitLab (443): `v5.1.2` = `4898c463` (nodo), `v5.1.4` = `7e060e4` (ZSilent), zokaweb `1a507db` |
| zoka.network | descargas 5.1.4 y 5.1.2, en vivo (`index-UvXzx9op.js`) |
| PC del usuario | ZSilent 5.1.4 instalada con `msiexec /passive`. Con ZSilent bloqueada, el nodo abrió el Stratum a los 21 s (`--stratum 0.0.0.0:3333 --mine-to …`, sin sync-only) |
| VPS | siguen en 5.1.1: la 5.1.2 no cambia nada de la red |

## Qué trae

- **Nodo 5.1.2:** `zoka help` muestra los comandos de la testnet v3 (nodo,
  billetera, exchanges, cadena local de prueba, releases y equipo de red), con
  la v1 al final como retirada (rama `ayuda-quantic-v3`).
- **Minero CLI 5.1.2:** si Defender borra o frena a XMRig, `get-xmrig` y `mine`
  leen la detección (`Get-MpThreatDetection`, por el archivo `\xmrig.exe` o por
  el PID frenado), abren `windowsdefender://history` y esperan a que el usuario
  la permita. Después vuelven a sacar `xmrig.exe` del zip verificado, que ahora
  queda en `xmrig-6.25.0`. Nada cambia Defender. Las guías nombran los relays de
  Zoka y apuntan a la de xmrig-proxy.
- **ZSilent 5.1.4:**
  - **Minería antes del login:** con el Stratum encendido, el nodo de antes del
    login ya lo abre, con la dirección de la wallet por defecto (pública, del
    setup). Si al iniciar sesión la wallet activa es la misma, el nodo no se
    reinicia.
  - **Aviso de Defender en la pantalla Stratum:** `defender-xmrig.ps1` (solo
    lectura; una prueba prohíbe `Add-Mp`, `Set-Mp`, `Remove-Mp` y `MpCmdRun`)
    encuentra la última detección de un `xmrig.exe` de las últimas 6 horas.
    La pantalla muestra qué se frenó, cuándo y desde qué archivo, con un botón
    que abre el historial de protección.
- **Guía de xmrig-proxy:** [XMRIG-PROXY.md](XMRIG-PROXY.md), probada en la
  testnet: el bloque 12.075 salió por el proxy.

## Ramas

| Repo | Rama | Commit | Qué |
| --- | --- | --- | --- |
| ZOKA | `release-5.1.2` (incluye `ayuda-quantic-v3` y `defender-guiado`) | `4898c463` | nodo y minero CLI 5.1.2 |
| zsilent-core | `defender-guiado` | `7e060e4` | ZSilent 5.1.4 |
| zokaweb | `descargas-5.1.4` | `1a507db` | descargas |

Todas entraron a su `main` por avance rápido.

## Archivos

| Archivo | SHA-256 |
| --- | --- |
| `zoka-cli-miner-5.1.2-windows-x64.zip` | `df90162531599aeb8c2a480db79ddb1c183cd5ea55d0fdb4979e1b3f1e8779a2` |
| `zoka-cli-miner-5.1.2-linux-x64.tar.gz` | `693a791358d8b5f0ad9bce3c0f4b7b5490e76c945d0bf5faea932fa7585f9402` |
| `zoka-5.1.2-linux-x64` | `f16a3f3e5aa642a494bc5f643b15a67a1e6d35e5ab793237d477d2a1258cd734` |
| `ZSilent-Core-5.1.4.msi` | `b7e41258baf2026d6ed0fadceefd8a3f22d6b52297fbd4ab6394b9c691e56f5b` |
| `zoka.exe` 5.1.2 (en el zip y en ZSilent) | `65eb6668ea0e82567e58d04baa19dc5d56f7b448c8310e7a85228275f295b5fb` |
| `zokahd.exe` 5.1.2 | `38e84602de97f786ec478805ca7bd85f7a8ea970eac93a9ce9df06d181c9bf17` |

Firmados con la clave de releases `61c2afa5…` (`zoka release sign`).
