# Traspaso: qué se está haciendo ahora

Registro vivo para que otro agente (Codex, Claude) siga donde quedó este. Cada
paso se marca al terminarlo, con su commit; lo que queda a medias dice en qué
punto exacto está. Lo histórico está en [HOJA-DE-RUTA-CLAUDE.md](../HOJA-DE-RUTA-CLAUDE.md).

## Hecho el 22-23/12/2026: los `.so` de ZKAPriv sobre la 5.5.0 y la build de mainnet (ramas)

Solo ramas, nada publicado ni unido a `main`. El detalle está en la fase 5
de [HOJA-MAINNET.md](HOJA-MAINNET.md).

- `checkpoint-genesis-app` `25078e7`: los `.so` de armeabi-v7a y arm64-v8a
  recompilados sobre la 5.5.0 (`native/build-android.ps1` con prioridad
  BelowNormal: 5 h con XMRig minando; la segunda rama, ya sin XMRig,
  1 h 40 min). En GitHub y GitLab.
- `mainnet-apps-genesis` `3565ce9` (desde `mainnet-apps`): une
  `checkpoint-genesis-app` (`c73330d`, `d581f1a`) y lleva los `.so` del
  motor unido. En GitHub y GitLab. Worktree
  `C:\tmp\zoka-wt\fase5-zkapriv-so\zkapriv`, anidado en el del nodo de esta
  rama (`fase5-zkapriv-so`, fuentes iguales a la v5.5.0).
- `gradlew test` y APK debug (testnet; en la rama de mainnet también la de
  mainnet) armados en las dos; los APK, en `C:\tmp\zoka-wt\fase5-apks`, sin
  instalar.
- Sigue: lo que falta para el ensayo 3 en la fase 5 de la hoja (el génesis,
  la autoridad y las semillas del ensayo en la app).

## Hecho el 22/12/2026: el génesis de los checkpoints en ZKAPriv y la web (ramas)

Con la autorización del 18/12 («Hacerlo ya, publicar con la fase 5»): solo
ramas, nada publicado ni unido a `main`. El detalle está en la fase 5 de
[HOJA-MAINNET.md](HOJA-MAINNET.md).

- ZKAPriv `checkpoint-genesis-app` (`a24c145`). Worktree
  `C:\tmp\zoka-wt\fase5-genesis-apps\zkapriv`, anidado en el del nodo para
  que `../..` sea la 5.5.0, con su propio `native\target`.
- Billetera web `checkpoint-genesis-web` (`975e3a6`). Worktree
  `C:\tmp\zoka-wt\zokawallet-genesis`.
- Esta nota y la de la hoja, en la rama `fase5-genesis-apps` del nodo
  (worktree `C:\tmp\zoka-wt\fase5-genesis-apps`).
- Sigue: recompilar los `.so` del teléfono, unir con `mainnet-apps` y armar
  las apps de ensayo (claves y bloque 1 del ensayo) para el ensayo 3.

## Hecho el 22/12/2026: la 5.5.0 publicada

Claude retomó el 22/12 lo que Codex dejó el 20/12 (ver abajo) y **publicó
la 5.5.0 completa**. Detalle, hashes y verificación en
[RELEASE-NODO-5.5.0.md](RELEASE-NODO-5.5.0.md). En resumen:

- Pruebas: biblioteca 1.196 (10 ignoradas), binario 105, fuzz 5, demás 5;
  `zoka-light` 7; WASM 8; ZSilent 114 (Tor de punta a punta en 83 s).
- Etiqueta `v5.5.0` en `a28b046f` (GitHub y GitLab, Latest, firmada);
  `zoka.exe` `2020877b…`, Linux `9a797080…`.
- VPS 1 y 2 en la 5.5.0 como autoridad (anterior en
  `/usr/local/bin/zoka-5.4.1`); el pool del VPS 2 con el binario de la
  release (anterior en `zoka-pool.4dbb31e2`).
- ZSilent `v5.5.0` (zsilent-core `main` `6f0b186`, etiqueta en `9137627`),
  MSI `533e42ea…`, instalada en la PC.
- Bitnex `classic-catalog` `24ce96f` con `bin-5.5.0`; zoka.network `main`
  `6db9903` desplegado (bundle `index-COIRpzPU.js`).
- Falta: el aviso de Discord (sesión principal).

Lo que sigue es cómo se llegó, paso a paso:

- `01be68be` este registro con los acentos de vuelta; `e84dc8a8` los textos
  públicos dicen «first quarter of 2027» (README, EXCHANGE-INTEGRATION,
  EXTERNAL-REVIEW, LISTADO-DATOS); `37d1b96f` la comisión del pool de la
  mainnet va a una billetera propia del pool.
- El binario de Linux que armó Codex (en el VPS 2, chroot Debian 11
  `/srv/zoka-bullseye`, desde un `git archive` de `743248a`) es
  `9a797080…e8c0`: la fuente es idéntica a la de git, pide glibc 2.30 y
  sincronizó la testnet en WSL (1.512 bloques en 5 min, el bloque 1000 igual
  al de la red, aceptó los checkpoints firmados por las semillas 5.4.1).
- La batería entera del nodo corre otra vez con `--features
  randomx,quantic-pq` en el `target` propio (registros en
  `C:\tmp\zoka-550-logs\tests-2212.*`), más `zoka-light` y el WASM.
- Orden que se siguió: pruebas → binarios firmados → GitHub y
  GitLab → VPS 1 y 2 → pool del VPS 2 → ZSilent 5.5.0 (worktree
  `C:\tmp\zoka-wt\zsilent-550`, rama `release-5.5.0`) → PC → Bitnex
  (worktree `C:\tmp\bitnex-550`, rama `node-550`) → descargas de
  zoka.network (worktree `C:\tmp\zokaweb-descargas-550`, rama
  `descargas-5.5.0` sobre `main` 8be7db1). Sin Discord: lo manda la sesión
  principal.

## En curso al 19/12/2026: cerrar la 5.5.0 y actualizar los sitios

Codex retoma la sesión de Claude del 18/12 a las 22:32. La entrada del 13/12
que sigue abajo es histórica; **no hay que repetir aquella prueba de carga**.

Autorizaciones del usuario recuperadas de esa sesión: publicar la 5.5.0
completa (GitHub, GitLab, seeds, pool, ZSilent, descargas y Bitnex); publicar
los sitios, tesorería 50/30/20 y papers 2.10; enviar los anuncios de pool y
Ecosystem; mantener las fechas originales del roadmap y marcar lo adelantado;
cambiar la meta de mainnet a **primer trimestre de 2027**. El génesis sigue
pendiente de su OK de lanzamiento. Ensayo 3: solamente claves descartables.

Trabajo activo en `C:/tmp/zoka-wt/nodo-5.5.0`, rama `nodo-5.5.0`. Integradas
`checkpoint-genesis`, `fase3-direcciones`, `fase3-llenos-bitnex`,
`pool-sin-custodia` y `fase4-vps`; HEAD de integración `e314c05`. Se conservaron
los ensayos completos de direcciones, carga y Bitnex. Versión elevada a 5.5.0;
compilación y pruebas en curso, **todavía sin publicar esta versión**. Compilación
Windows en el `target` propio de este worktree, para no reutilizar binarios
obsoletos de otro árbol. No actualizar servicios hasta verificar artefactos.

Web oficial: `C:/tmp/zokaweb-1812`, rama `web-1812`, incluye tesorería y papers.
Textos Docs/Technology/roadmap corregidos; 19 pruebas OK, PDFs regenerados.
Revisión visual en curso en `C:/tmp/estilo-1912/{wallet,explorer,faucet,pool}`.
El pool ya funciona en testnet. Swap de 2 GB habilitado en ambos VPS y fstab.

También autorizados: swap de 2 GB por VPS y limpieza acotada de artefactos
antiguos, conservando binarios de rollback; API futura `api.zoka.network`;
comisión mainnet del pool 1% en billetera separada. Integración del génesis en
wallet web y ZKAPriv **en ramas, publicación recién en fase 5**. No leer claves
ni billeteras. Los envíos los hace el usuario.

Próximo paso: compilar y probar el nodo, revisar ZSilent 5.5.0 y preparar los
paquetes firmados; actualizar este registro al terminar cada bloque.

## En curso al 13/12/2026: corregir saturación de la API y repetir carga

Codex retoma por pedido del usuario. **La prioridad vigente es la red y el
mempool**, no volver a publicar la 5.1.6. Rama `prueba-carga-1312`, sobre
`85c33168`. Informe de Claude:
[PRUEBA-CARGA-2026-12-13.md](PRUEBA-CARGA-2026-12-13.md).

Hallazgos comprobados en los registros: ráfaga de 32 a la vez, 5 aceptados;
ráfaga de 32 con paralelismo 4, 13 aceptados. Todos los aceptados se minaron.
Hubo 503 también en `/status`, conexiones cortadas durante la subida y
reservas de entradas tras respuestas inciertas. No liberar reservas a
ciegas: una transacción puede haber llegado aunque se pierda su respuesta.

Hecho por Codex (sin commit; Claude retomó a las 21 h cuando a Codex se le
acabó el cupo): admisión separada (`LocalGate`: 4 permisos para lecturas
livianas, cola de 64 con espera de 20 s para lo pesado), reenvío idempotente
de `POST /transactions` (`already_known`), `submit_payment` con reintentos y
consulta del txid en la wallet y el RPC, mensajes «node is busy», pruebas de
regresión nuevas en `stark_api` y `stark_wallet`. El detalle y el estado de
cada punto están en la sección 3 del informe.

Commits: `6b7f56bc` (lo de Codex más dos pruebas corregidas por Claude) y
`9f4f5ff8` (reenvío entre pares, punto 3.7). Las pruebas de `stark_api`,
`stark_wallet` y `stark_node` pasan (48 OK) **solo con `--features
quantic-pq`**: sin la feature el filtro deja 0 pruebas y parece que anduvo.
El `zoka.exe` 5.3.0 que había en `target/release` quedó copiado en
`target/carga-2026-12-13/zoka-5.3.0-antes.exe` (sha256 `cf015918…`).

**Ráfaga 3 con el binario nuevo (21:41): 32 de 32 aceptados en 16 s, dos
bloques llenos de 16, `/status` contestó 230 de 231 veces.** El nodo de
prueba quedó apagado; nada publicado.

**Reenvío inmediato (`9c6bbea6`):** `NodeState::admit` despierta las
sesiones con cada pago que entra al mempool (vuelta solo de mempool, como
mucho una por segundo) y el empuje ofrece todo lo que el par no tiene, de a
16, sin resubir lo que el par rechazó hasta el próximo bloque. 57 pruebas OK
(con `stark_net`). **Ráfaga 4 (23:56): 32 de 32, el nodo de ZSilent los tuvo
todos a los 20,6 s (antes 30,9 s); el VPS a los 42,5 s, frenado por la subida
de la casa (0,74 MB por pago y semilla).** Nodo de prueba apagado.

**Dificultad de la mainnet (3.3, D14, 14/12):** vida media de 30 min y hora
adelantada de 30 min como mucho, solo en la mainnet (`halflife_secs`,
`max_future_secs`). Dificultad inicial: sigue en 16 bits. La testnet no
cambia. Simulación en `scripts/prueba-carga/simular-dificultad.py`; datos en
HOJA-MAINNET.md (D14). Propuesta sin hacer: llevar la testnet a lo mismo por
altura, reanclando la ASERT en ese bloque, para que corra antes del génesis.

**Saldo lento (3.4, 14/12):** la primera lectura de una billetera nueva bajó
de 43,7 s a 6,0 s:
- el nodo guarda lo que cada bloque lleva en su página, bajo su hash
  (`scan_entry`, prefijo `scan2-cache-v1:`): las 235 páginas pasan de 28,4 s
  a 1,7 s después de la primera vez;
- la billetera prueba las salidas en todos los núcleos (`open_outputs`).

- el árbol de notas: a más de 230 bloques de la punta (`EXACT_DEPTH`) la
  billetera mete las notas sin subir los hashes (`NoteTree::push_leaf`) y
  hashea una vez (`rehash_from`) contra el `state_root` del último bloque,
  al final de cada página y antes de cada copia; los últimos 230 bloques,
  exactos como antes. Procesar las 235 páginas: de 13,4 s a 4,3 s; la
  primera lectura de punta a punta, de 15 s a 6,0 s (43,7 s al empezar).
  Lo que se cede (en qué bloque figura una salida a más de 230
  confirmaciones) está en 3.4.

Pruebas: 58 OK del nodo y 12 de `light::` más la del árbol en `ledger::`.
Propuesta sin hacer: billetera nueva desde su altura con el borde del árbol
firmado (ya no hace falta para la velocidad).

Pendiente: cuando el usuario dé el OK, una release con esto (cambia la
respuesta de `POST /transactions` repetido: 200 en vez de 422). Propuesta
sin hacer: un pedido P2P que espere cambios del mempool del par, para que
el nodo detrás de NAT no espere su ciclo de 5 s.
Nada se publica sin OK. El pedido actual autoriza repetir la batería; no
usar billeteras personales.
Evidencia original copiada a `target/carga-2026-12-13/antes/` sin claves.
El nodo de prueba usa 9195 y una identidad propia; ZSilent usa 9140.
La publicación de versiones y los despliegues siguen requiriendo OK aparte.

## 7/12/2026: checkpoints por bloque, publicado y activo

El usuario pidió retomar a Claude, revisar omisiones y completar el trabajo.
Rama `firma-cada-bloque` en nodo, zokaweb y zokaexplorer. El trabajo vigente
es el nodo 5.1.6, ZSilent 5.1.8 y la acreditación temprana en Bitnex
(`../exchange`, commit de Claude `3c17ed2`). No usar los estados históricos
siguientes como pendientes actuales. La hoja de ruta llega a la 5.1.5/5.1.7.

Claude dejó 45 pruebas de checkpoints aprobadas, cambios sin commit en los
tres repos y los papers 2.8 generados. Codex completó la revisión:

- Nodo `df07409`: cadencia nueva, persistencia atómica y durable; 47 pruebas
  de checkpoints, 112 de Quantic y 34 de almacenamiento aprobadas (son
  subconjuntos con solapamiento; 3 ignoradas en Quantic).
- Bitnex `82731a8` + documento `a25c572`: retiros solo con checkpoint,
  incluidas órdenes en cola; conserva confirmaciones reales y el arreglo
  previo del identificador de 128 caracteres (migración 0037). La batería
  completa dejó 305 aprobadas, 17 omitidas por PostgreSQL y un timeout; ese
  archivo pasó aislado (2 pruebas). Tipos y build web/API aprobados.
- Web `8bd5244` y explorador `32c8192`: textos y descargas listos; 17 y 21
  pruebas y ambos builds aprobados. Papers 2.8 regenerados.
- ZSilent `aa847d1` + documento `f0144c5`: 5.1.8 con nodo 5.1.6. Batería
  normal y 2 E2E con nodo real aprobadas. MSI extraído sin instalar: nodo,
  zokahd y Tor coinciden por hash. Firmado y verificado.
- Windows: ZIP 5.1.6 armado y verificado; sincronización acotada a 2 bloques
  en datos temporales y checkpoint real aceptado.

- Linux: compilado en el Debian 11 aislado del VPS2 (unidad
  `zoka-516-codex-build-cached`, ya terminada), glibc 2.30, checkpoint vivo
  aceptado y dos bloques iguales a Windows. Artefactos traídos a
  `target/cli-miner/5.1.6/`.

**Cierre de Claude (7/12, tarde):** revisó lo de Codex y completó lo que
faltaba. Bitnex `6fe27a7`: la conciliación marcaba como problema los
depósitos de Zoka finales con menos de 20 confirmaciones. Release del nodo:
`target/cli-miner/5.1.6/publish/` con `SHA256SUMS.txt` común firmado y
verificado (antes solo había sumas del ZIP, sin firma). Cuerpo de la release
con el enlace a `main`. En el VPS2 quedaban montados `/dev` y las fuentes
dentro del chroot; se desmontaron. Después, con el OK del usuario,
se publicó y activó todo (sección «Activación» de la nota de la release).
**No queda nada pendiente de este trabajo** salvo la prueba de depósito en
Bitnex con fondos propios y el envío del aviso de Discord, que hace el usuario.

Detalle: [RELEASE-NODO-5.1.6.md](RELEASE-NODO-5.1.6.md).
Respaldo de los cambios encontrados: `target/cierre-checkpoints-2026-12-07/`.
ZSilent actual se trabaja en `C:/tmp/zoka-wt/zsilent-sin-cola`; la copia
`zsilent-core/` es vieja y tiene cambios ajenos que se conservan.

El acuerdo recuperado con Claude: preparar y probar todo; **publicar nodo,
ZSilent, sitios y actualizar VPS requiere un OK aparte**. No se tocaron
claves ni billeteras del usuario. Bitnex tiene además cambios locales previos
en el identificador de depósitos (migración 0037) que se conservan.

## Estado al 13/11/2026: ZKAPriv 4.1 de prueba instalada

Codex retoma el rediseño que Claude dejó a medias, por pedido del usuario,
con el Samsung SM-A135M conectado. Rama `rediseno-vidrio` del repo `zkapriv`.
Plan recuperado en `zkapriv/docs/PLAN-REDISENO-4.1.md`: todas las pantallas,
botones negros con letras rosa en ambos temas, Receive con un solo QR y
selector, restauración con 24 casillas. Receive y las casillas ya estaban
commiteados (`3fbc06b`, `3550b61`); el resto seguía sin compilar.

Se completaron navegación de Reset, Settings, PIN compartido, billeteras,
escáner y vista de diseño. **75 pruebas JVM y 6 instrumentadas sin fallas**;
22 pantallas revisadas en claro y oscuro a 360 dp y letra al 110 %.
Instalada la variante **ZKAPriv Testnet 4.1.0 (20)**,
`com.zoka.zkapriv.benchmark`, con `adb install -r`. Se conserva la app
habitual `com.zoka.zkapriv`. No se leyó el almacén ni se probaron envíos.
No se publica ni se integra a `main`.
Evidencia local en `target/zkapriv-rediseno-2026-11-13/` (incluye parche del
trabajo de Claude antes de continuar).

Guardado en `c8787e0` (rediseño) y `745a3bd` (teclado de los diálogos),
ambos en la rama `rediseno-vidrio` de GitHub y GitLab. El repo zkapriv queda
limpio. APK de prueba final: SHA-256 `3a2d17f9…`.

Validación y hash del APK en `zkapriv/docs/VALIDACION-4.1.0.md`. Sigue la
revisión del usuario en la app de prueba; los envíos, la restauración de su
billetera y la biometría los prueba él. Publicar la 4.1 sigue pidiendo su OK.

## Estado al 12/11/2026: testnet v3 en vivo

La testnet v3 está lanzada y publicada (detalle, hashes y commits en la
entrada «12/11» de la [hoja de ruta](../HOJA-DE-RUTA-CLAUDE.md)). Versiones
vigentes: nodo y minero **5.0.1**, ZSilent **5.0.1**, ZKAPriv **4.0.0**.
`main` = `protocolo-v3` en ZOKA (`e1907d03`), ZSilent (`717105b`) y zkapriv
(`49c6b68`); zokaweb `main` = `testnet-v3` (`0c3a221`).

| Dónde | Estado |
| --- | --- |
| PC (seed1, autoridad 0) | ZSilent 5.0.0 instalada (falta pasar a 5.0.1, con ZSilent cerrada); mina con XMRig por su Stratum |
| VPS 1 (seed2, autoridad 1) | zoka 5.0.1, explorador, túnel, .onion y faucet |
| VPS 2 (seed3, autoridad 2) | zoka 5.0.1 |
| Teléfono | ZKAPriv 4.0.0, sin billetera creada |
| Faucet | anda; espera los 20.000 ZKA que manda el usuario a su dirección completa |

Para cambiar el binario de los VPS dentro de la misma red:
`scripts\vps-actualizar-binario.ps1 -Binary <zoka de Linux> -Version <x.y.z>`.

## Estado al 11/11/2026 (tarde): protocolo v3 en ramas

El usuario pidió cerrar los diez puntos de la revisión. Lo que cambia el
consenso está en ramas **`protocolo-v3`**, que salen de las
`endurecimiento-sin-consenso`. No hay nada publicado, instalado ni
reiniciado: la testnet v2 sigue con los programas de hoy.

| Repo | Dónde | Qué |
| --- | --- | --- |
| ZOKA | esta carpeta | pool v3 (`6d1afcfa`), nodo v3 y checkpoints de k de n (`d4124934`), varias direcciones y documentos (después) |
| ZSilent | worktree `target/zsilent-endurecimiento` | `16acbac`: testnet v3 en su carpeta, con las wallets y el setup de la v2 |
| zkapriv | `zkapriv/` | `65c4d2a`: el motor con varias direcciones |
| zokaexplorer | `zokaexplorer/` | `94afe90`: la página Network con el checkpoint de k de n |

### Cómo seguir con el protocolo v3

1. Lo que decide el usuario está en la entrada «11/11 (tarde)» de la
   [hoja de ruta](../HOJA-DE-RUTA-CLAUDE.md): la autoridad (1 de 1 o 2 de
   3), el génesis, las semillas y publicar.
2. Antes de lanzar, medir un pago 8→2 en el teléfono de 32 bits y recompilar
   lo que va a los usuarios (WebAssembly, `.so`, MSI, nodo de Linux).
3. Los botones de «nueva dirección» en las tres apps.

## Estado al 11/11/2026 (mañana): clave de entrantes en las apps y autoridad automática

Codex siguió la revisión el 10/11 a la noche y se quedó sin cuota (hasta el
17/11) con cuatro subagentes a medio hacer. Claude retomó el 11/11 a pedido
del usuario. **Decisión del usuario del 11/11 (a Codex): «todo lo que sea
ZSilent y ZKAPriv debe ser automático, que el usuario haga lo menos
posible».** El detalle, con commits y pruebas, está en la entrada del 11/11
de la [hoja de ruta](../HOJA-DE-RUTA-CLAUDE.md).

Todo está en ramas `endurecimiento-sin-consenso`, sin integrar, publicar ni
instalar:

| Repo | Dónde | Último commit |
| --- | --- | --- |
| ZOKA | esta carpeta | ver `git log` |
| ZSilent | worktree `target/zsilent-endurecimiento` | ver su `git log` |
| zokawallet | `zokawallet/` | `48863f8` |
| zokaexplorer | `zokaexplorer/` | `8de18f5` |
| zkapriv | `zkapriv/` | `f93fe33` (Codex) |

### Cómo seguir

1. **libFuzzer en el VPS 2.** El permiso para escribir y ejecutar en el VPS
   lo frenó el clasificador de Claude Code: lo lanza el usuario o lo
   autoriza. Las fuentes de `2092af80` ya están en `/root/zoka-fuzz-src`
   (SHA-256 del tar `6b887b71…`). El comando está en la hoja de ruta.
2. **ZKAPriv:** recompilar `libzoka_mobile.so` (armeabi-v7a y arm64-v8a) en
   el VPS 2 con el pool nuevo, armar el APK y probar en el teléfono.
3. **Antes de instalar en la PC autoridad** la ZSilent con la protección de
   Windows: confirmar el respaldo de las claves en D: o exportar el respaldo
   cifrado al primer arranque (`docs/CHECKPOINTS-AUTORITATIVOS.md`).
4. **Integrar a `main` y sacar versiones** de nodo, ZSilent, billetera web,
   ZokaScan y ZKAPriv. Publicar pide su OK.

## Estado al 10/11/2026: batería terminada y trabajo recuperado

El usuario pidió retomar a Claude, que se detuvo mientras corría el fuzzing
del nodo. La tarea vigente es la **revisión técnica sin cambios de consenso**
de la entrada del 10/11 en la hoja de ruta. La tarea del móvil del 3/11 que
figuraba arriba en este archivo quedó vieja: ZKAPriv 3.0.0 y la billetera web
se publicaron el 4/11, según esa hoja.

### Lo que quedó terminado

Rama `endurecimiento-sin-consenso`, sobre `main` (`c276021a`):

- `7a25c90f`: dependencias con seis avisos de seguridad corregidos.
- `f372d598`: clave de vista solo de entrantes, disponible en biblioteca y CLI.
- `f274b8e7`: validar el árbol de notas guardado antes de abrir la billetera.
- `720c863b`: lectura de claves de autoridad cifradas; **sin activar en la PC**.
- `1491bea`: fuzzing determinista del pool y nodo, seis objetivos de
  libFuzzer y protección frente a pánicos del verificador. Claude lo dejó
  escrito y probado; Codex recuperó los resultados y guardó el commit.

**La última prueba terminó a las 21:54:30 (Argentina). No queda una batería
corriendo.** Resultados de los registros de Claude, verificados al retomar:

| Batería | Resultado |
| --- | --- |
| Pool completo | 36 aprobadas, 0 fallas; 119,36 s |
| Nodo, selección de módulos de esta revisión | 201 aprobadas, 0 fallas; 3 ignoradas y 883 filtradas; 228,17 s |
| Fuzzing del nodo | 4 aprobadas, 0 fallas; 61,31 s |
| Fuzzing del pool, escala 20 | 9 aprobadas, 0 fallas; unas 500.000 entradas; 1.178,10 s |

Evidencia conservada en `target/endurecimiento-2026-11-10/`, con copias
comparadas por SHA-256. Alcance, limitaciones y comandos en
[FUZZING.md](FUZZING.md). La pasada extendida es anterior a la protección
del verificador; las pruebas finales del pool y nodo cubren el código final.
No hizo falta repetirlas para guardar el trabajo. No se probaron aplicaciones,
teléfonos ni la red pública en esta tanda.

### Cómo seguía el 10/11 (superado por lo de arriba)

1. Correr los seis objetivos de **libFuzzer guiado por cobertura en Linux**:
   hasta ahora solo compilaron en Windows. La pasada determinista extendida
   no reemplaza ese trabajo. Preparar el VPS sin interferir con sus nodos y
   registrar límites, semilla, duración y resultados.
2. Integrar la clave de vista de entrantes a las aplicaciones (ZSilent,
   billetera web, ZKAPriv y ZokaScan) y validar cada una.
3. El usuario decide cómo ingresar la contraseña de las claves de autoridad;
   él cifra sus claves. No leerlas ni activar el cifrado por cuenta propia.
4. Integración a `main`, paquetes y publicación siguen pendientes. **No hubo
   release, deploy ni instalación de esta rama.** Publicar requiere su OK.

Los cambios de consenso y las otras mejoras de la revisión están enumerados
en la hoja de ruta; no se mezclan con este cierre.

## Registro histórico al 3/11/2026, retomado por Codex

Lo que sigue conserva el traspaso de ese día, incluidos pendientes que Claude
resolvió después. No es el estado actual; consultar arriba y la hoja de ruta
antes de volver a ejecutar sus pasos.

### ZKAPriv en curso (3/11, después de las 18 h)

El usuario pidió trabajar con el Samsung SM-A135M conectado (armeabi-v7a):
Home limpio con saldo/Quantic/privacidad; navegación inferior Home, Send,
Receive y Activity; cuadrícula animada durante la prueba, check rosa al
aceptar y error rojo; saldo actualizado con la app abierta. **Corrección
explícita del usuario: toda la interfaz de Zoka va en inglés**, aunque la
conversación y este traspaso sigan en castellano. Esa decisión reemplaza la
regla general de idioma para los textos del producto.

Se trabaja en `zkapriv`, rama `zkapriv-v2`, conservando y revisando los cambios
del 31/10. Respaldo previo en `target/zkapriv-3-review/previous-work.patch`
y `previous-native.tar.gz`. No se leyeron claves ni el almacén del teléfono.
La app vieja `com.zoka.zkapriv` (2.1.3, sin motor STARK) no fue reemplazada.
La variante `com.zoka.zkapriv.benchmark` ya estaba instalada desde el 30/10
y se actualizó con `adb install -r`, conservando sus datos. Ahí está abierta
la vista de diseño con datos ficticios; no se abrió el almacén. Esa variante
de octubre es la que hay que usar para las pruebas v2 con el usuario, no
pedirle restaurar en la app vieja. Falta instalar el APK con el motor nuevo;
el APK de diseño aún lleva `.so` previos y no sirve para probar envíos.

- Ya compilaron interfaz y 53 pruebas de red/UI, incluidas recuperación de
  sincronización y montos con coma decimal. Repetidas sin fallas a las 18:27
  (`gradle-final-ui.log`). Capturas comprobadas `home-final-dark.png` y
  `proof-final-light.png`: todo en inglés y barras del sistema acordes al tema.
  Solo queda recompilar un retoque de etiqueta en Receive y formato del código.
- Motor Android compilándose en VPS2: unidad `zkapriv3-native-build`, registro
  `/root/zkapriv3-native-build.log`, fuentes `/root/zkapriv3-src`. NDK r27d
  instalado y verificado. Script `native/build-android-linux.sh`. Ambos ABI
  deben completarse antes del release; no mezclar con los `.so` anteriores.
  **armeabi-v7a terminó a las 18:43**: `libzoka_mobile.so` SHA-256
  `3ed07e893e6e9d8f6ec70c3dc0c9ab52ccfc4e0348ce8ce42144a21ccc10c385`, copiado
  al repo y verificado; los tres símbolos JNI están exportados. ARM64 sigue
  compilando. APK debug para el Samsung en `gradle-native-v7a.log`.
  La copia del nodo incluye también los manifiestos públicos de `docs/`.
  El enlace LTO necesitó memoria adicional: swap temporal de 4 GiB en
  `/root/zkapriv3-build.swap` (no está en fstab), unidad limitada a 6 GiB RAM
  y 3 GiB swap. Al terminar ambos ABI: `swapoff` y borrar solo ese archivo
  temporal. El script mejorado local difiere del que está corriendo: copiarlo
  después de que termine la unidad, no modificar el archivo en ejecución.
- Falta validar el motor nuevo en el teléfono, firmar y comparar certificado,
  actualizar sin borrar datos y hacer pruebas reales con los envíos del
  usuario. No publicar el APK hasta completar esas pruebas.
- Prueba instrumentada lista: `StarkReadOnlyInstrumentedTest` crea un estado
  temporal aislado, consulta HTTPS/checkpoint y vuelve por P2P y Arti/Tor.
  No manda pagos ni lee el almacén del usuario. Ejecutar solo esa clase; las
  instrumentadas viejas esperan el servicio de la red v1, que ya no se empaqueta.
  Detalle de pruebas en `zkapriv/docs/VALIDACION-3.0.0.md`.

### Primera etapa terminada

El plan vigente está conservado en [PLAN-CIERRE-2026-11-03.md](PLAN-CIERRE-2026-11-03.md),
recuperado de `C:/Users/mderramus/.claude/plans/sprightly-swimming-papert.md`.
Orden acordado: nodo/minero 4.0.4 y ZSilent 4.0.6, ZKAPriv 3.0, vigilante y
mejoras de red/privacidad. El usuario autorizó publicar las versiones cuando
pasen las pruebas y los hashes coincidan; los anuncios de Discord se muestran
antes. No instalar ZSilent sin que lo pida.

- **Infraestructura:** seed2, explorador, túnel y .onion en `13.140.206.10`;
  seed3 y compilación Linux en `13.140.206.11`. SSH por 443 con la identidad
  `~/.ssh/zoka_vps` y `~/.ssh/known_hosts_zoka_vps`. No leer claves ni archivos
  de credenciales. Las claves de checkpoints siguen únicamente en la PC.
- **PC libre:** nada de WSL ni servicios/minería iniciados en segundo plano.
  Windows se compila acá por autorización del usuario; Linux y el motor
  Android en VPS. No levantar el explorador local: comparte identidad con seed2.
- **Etapa 1 cerrada y publicada (3/11, 17:44, Argentina):** nodo y minero
  `v4.0.4` = `50588833`, ZSilent `v4.0.6` = `162743d`; etiquetas y código en
  GitHub y GitLab. La rama del nodo se integró a `main` sin reescribir historia.
  Los releases anteriores quedaron marcados como reemplazados. Pruebas y
  hashes en [RELEASE-4.0.4.md](RELEASE-4.0.4.md).
- El ZIP anterior quedó conservado en
  `target/cli-miner/4.0.4-descartado-sin-seed3`.
- **Linux:** fuente archivada de `ced0cfce` en `/root/release404-src` del VPS 2;
  servicio temporal `zoka-release404-build`, registro `/root/release404-build.log`,
  salida `/root/release404-artifacts`. Compiló en Debian 11 aislado en 24 min
  31 s; requiere glibc 2.30. El servicio terminó con un error del empaquetador
  al leer CRLF: corregido en `6043b5e`, copiado al VPS y reempaquetado sin
  recompilar. No quedan compilaciones en marcha.
- **ZSilent:** worktree `target/zsilent-4.0.6`, ahora en `main` (`162743d`).
  El `ZSilentAppState.kt` modificado en la copia habitual queda intacto.
  MSI armado y extraído; 84 pruebas sin fallas, incluidas v2 y Tor real.
  Release público, con sus tres archivos descargados y verificados por hash.
  Archivos en `target/zsilent-4.0.6/build/release/4.0.6`; copia descargada en
  `target/release-verify/zsilent-4.0.6`. No se instaló.
- **Paquetes publicados:** ZIP y tar.gz en `target/cli-miner/4.0.4`; copia
  descargada en `target/release-verify/node-4.0.4`. Windows: hashes, semillas
  nuevas y comandos en una ruta con espacios. Linux: sincronizó desde cero
  hasta el bloque 3958 en 453 s, mismo hash que el explorador, dos pares,
  sin relay ni minería, checkpoint 3923 seguido. Pruebas: 55 del nodo y 22
  del pool aprobadas. Los procesos de prueba se cerraron.
- **Web publicada:** `zokaweb` `89bef6a`, en ambos remotos; despliegue
  `https://b328a0cf.zokaweb.pages.dev`. Versiones 4.0.6/4.0.4 y guía con las
  semillas permanentes. Siete pruebas y build aprobados; JS/CSS de zoka.network
  coinciden por SHA-256 y las tres descargas públicas responden HTTP 200.
- **Sigue ZKAPriv 3.0:** recuperado el informe del agente de Claude en
  `target/zkapriv-informe-claude-3nov.json`. Antes del APK faltan conectar la
  confirmación HTTPS del checkpoint, mostrar verificación/pares, revisar los
  cambios locales (incluido el `isActive` que no compila) y recompilar ambos
  ABI. El nodo en `main` ya incluye todo lo que necesita el motor móvil.
  La prueba de envíos la hace el usuario. Después siguen vigilante y etapas
  técnicas del plan; no se publicaron anuncios de Discord.

## Estado histórico al 30/10/2026, mediodía (Claude)

- **Testnet v2 en marcha.** Bloque 1 `69249437…`, cadena `zoka-quantic-testnet-v2`.
  La semilla es la PC del usuario: ZSilent 4.0.4 (nodo 4.0.2, API 127.0.0.1:9140,
  Stratum 3333) y XMRig minando a la wallet del equipo (`zsilent`).
- **Publicado:** nodo y minero CLI 4.0.2, ZSilent 4.0.4, zoka.network y zokascan.cc
  (con api.zokascan.cc). Todo en GitHub (`zoka-network/*`) y GitLab (`zokanetwork/*`).
- **Lo que corre en la PC y cómo se levanta** (siempre con `explorer.exe`):

  | Proceso | Lanzador | Comprobar |
  | --- | --- | --- |
  | ZSilent 4.0.4 | `%LOCALAPPDATA%\ZSilent Core\ZSilent Core.exe` (el usuario entra con su contraseña) | `http://127.0.0.1:9140/status` |
  | XMRig vigilado | `target\v2-genesis-2026-10-29\launch\xmrig-equipo-oculto.vbs` (sin ventana; se relanza solo a los 10 s; `detener-xmrig.cmd` lo para) | su `xmrig.log`, "accepted"; `vigilancia.log` |
  | Nodo del explorador | `%APPDATA%\Zoka\.zoka\explorer-node\explorer-node-oculto.vbs` (sin ventana) | `http://127.0.0.1:9181/status` |
  | Túnel de Cloudflare | `%APPDATA%\Zoka\.zoka\cloudflared\tunnel-zokascan-oculto.vbs` (sin ventana) | `https://api.zokascan.cc/status` (error 1033 = túnel caído) |

## Trabajo en curso (pedido del usuario: «avanzá con todo lo que puedas»)

Orden elegido. Lo público (deploy, release, anuncio) se deja listo y se
publica solo con el OK del usuario.

1. [x] **XMRig se relanza solo.** Se había cerrado dos veces junto con ZSilent,
   sin error en su registro ni en los eventos de Windows. ZSilent solo mata sus
   propios `zoka.exe`. Lo más probable es que se haya cerrado su ventana. Ahora
   corre sin ventana con un vigilante (`xmrig-vigilado.cmd`); probado
   matándolo: volvió a los 10 s. Los lanzadores viven en `target/`, fuera de
   git.
2. [x] **Anuncio para Discord** de la testnet v2, ZokaScan, la clave de vista
   y ZSilent 4.0.4: [docs/ANUNCIO-testnet-v2-zokascan-BORRADOR.md](ANUNCIO-testnet-v2-zokascan-BORRADOR.md),
   en castellano y en inglés, cada uno de menos de 2.000 caracteres. Lo pega
   el usuario.
3. [x] **Papers 2.6** (zokaweb `45170ee`, pusheado, **sin desplegar**): la
   clave de vista exportada (semilla de vista, clave de salida y dueño), el
   escaneo en el navegador, sin Tor (y el modo planificado) y la API pública.
   El litepaper ya no dice que ZokaScan está fuera de línea. PDF rearmados.
   Para publicar: `npm run build` y
   `npx wrangler pages deploy dist --project-name zokaweb --branch main`, con
   el OK del usuario.
4. [x] **Segunda semilla** (lo que se puede hacer sin un operador):
   - [docs/SEMILLAS.md](SEMILLAS.md): por qué, cómo se prueba un manifiesto
     con `--seeds` y cómo se fija y se publica;
   - minero CLI: comando `node-id` (`show-node-id.cmd`), que muestra los dos
     ids públicos; probado en Windows y en Linux (WSL), y da la misma
     identidad en cada corrida;
   - guías README/LEEME: «Help the network» / «Ayudá a la red».
   Sale en el próximo paquete CLI: necesita un nodo 4.0.3, porque el armado
   exige que `zoka.exe` sea la versión de `Cargo.toml`. **Falta** que alguien
   ofrezca un nodo siempre prendido; lo pide el anuncio.
5. [x] **Modo Tor (publicado el 30/10):** diseño en [docs/MODO-TOR.md](MODO-TOR.md), con sus etapas
   E1 a E5 y su registro. Código en la rama `modo-tor` (pusheada). Seguir por
   la primera etapa sin marcar.
   - E1 y E2 hechas (`644b3e9f`, `85e5be88`).
   - E3 hecha: `SocksDialer` (por `tor.exe`), probado contra la red Tor real
     (conexión a una .onion nueva en 28 s, 2 bloques y 1 entregado en 39 s).
     La prueba ignorada
     `a_node_syncs_through_tor_from_an_onion_seed`. Se corre con
     `ZOKA_TEST_TOR_EXE=.../third_party/tor/windows-x86_64-0.4.9.14/tor.exe`
     y `cargo test --release --features quantic-pq --lib tor_from_an_onion -- --ignored --nocapture`.
   - E4a hecha: opciones `--tor`, `--stream-listen` y `--stream-address`, probadas
     con `scripts/probar-modo-tor.ps1` (6 minutos siguiendo a la semilla solo por
     Tor). Siguen E4b (semilla .onion real y manifiesto, con OK del usuario) y
     E5 (ZSilent).
6. [x] **Caché de /scan en el borde** (desplegada el 30/10): una Pages Function en
   zokascan.cc, para que la PC no sirva cada página de escaneo.

## Autorizaciones del usuario (30/10, 14:00, antes de irse un rato)

Dadas por escrito en la conversación; valen para este trabajo:

1. **Nodo y minero CLI 4.0.3:** Modo Tor por CLI (`--tor`), semilla .onion en el
   manifiesto y `node-id`. **Publicar** (release, merge a `main`, web) cuando
   pase la prueba contra la testnet real por Tor.
2. **ZSilent 4.0.5:** interruptor "Tor" opcional y apagado por defecto en
   Network privacy, con `tor.exe` de vuelta en el MSI. **Armar y publicar**
   cuando esté probado.
3. **Instalar ZSilent nueva en la PC aunque el usuario no esté.** Se cierra
   ZSilent (semilla y Stratum) y la cadena queda frenada hasta que el usuario
   vuelva a entrar.
4. **Desplegar** los papers 2.6 en zoka.network y la caché de las páginas de
   `/scan` en zokascan.cc.

Tor es **opcional** (decisión del usuario): nunca obligatorio.

## Bitácora

- 30/10: se crean `AGENTS.md` y este archivo.
- 30/10, 13:58: semilla .onion en marcha. `tor-seed` (sin ventana) con la .onion
  `u2soz3q63237afuccfxf3jzytpljpbxpvyzt3jumrr45ukzowdakayqd.onion:9444`, y el nodo del
  explorador con el binario de `modo-tor`, `--stream-listen 127.0.0.1:9444` y
  `--stream-address`. Respaldo: `explorer-node\zoka-4.0.2.exe` y `explorer-node-4.0.2.cmd`.

- 30/10, tarde: **E4b, E5 y releases en marcha**:
  - **Nodo 4.0.3** (rama `modo-tor`, sin merge a `main` todavía):
    - seed2 con su .onion en el manifiesto;
    - descarga en tubería (16 pedidos) y atajo del ancestro común: por Tor
      pasó de 0,5 a 3 bloques/s;
    - ficha estable en el saludo, para que un circuito cortado no trabe la
      conexión;
    - corte por 60 s de silencio;
    - `.gitattributes` con `*.sh eol=lf`.
  - Prueba contra la testnet real: `scripts/probar-modo-tor-testnet.ps1 -Seeds builtin`.
  - **Minero CLI 4.0.3:** `-Tor` / `--tor` y guías. Paquete de Windows
    `c37a2ceb…`; el de Linux, compilando en WSL.
  - **ZSilent 4.0.5** (zsilent-core, rama `modo-tor`, `db9d6ca`):
    - interruptor de Tor opcional;
    - MSI con Tor, armándose en `target/zsilent-4.0.5`.
  - **Web** (zokaweb `613eb92`) y caché de `/scan` (zokaexplorer `a734c88`):
    commiteadas, sin desplegar.
  - **Falta:**
    - merge de las ramas `modo-tor` a `main`;
    - etiquetas, releases, despliegues e instalación de ZSilent 4.0.5 (todo
      autorizado);
    - actualizar la hoja de ruta.
- 30/10, 16:15: **todo lo autorizado está hecho**:
  - releases v4.0.3 (nodo y CLI) y v4.0.5 (ZSilent), con hashes
    verificados; la 4.0.2 y la 4.0.4 quedaron marcadas como reemplazadas;
  - zoka.network y zokascan.cc desplegados;
  - ZSilent 4.0.5 instalada en la PC; la cadena está frenada en 1110 hasta
    que el usuario entre.
  **Pendiente:**
  - el anuncio en Discord (lo pega el usuario);
  - una segunda semilla fuera de la PC;
  - ZKAPriv para la v2.
- 30/10, noche: **ZKAPriv 3.0** (rediseño visual y v2 STARK), en marcha. El
  usuario dejó la sesión en automático. Plan:
  `zkapriv/docs/PLAN-ZKAPRIV-3.md`, rama `zkapriv-v2` del repo zkapriv. Seguir
  por la primera etapa sin marcar de ese plan.
- 30/10 a 31/10: **ZKAPriv 3 avanzó en dos sesiones.** En la rama
  `zkapriv-v2` de zkapriv:
  - E0 (inventario) y E1 (diseño de ZSilent, ícono Z-Q);
  - E2: el motor v2 (`native/src/stark.rs`, compilado para los dos ABI);
  - las pantallas nuevas en `ui/quantic/`.

  El 31/10, otra sesión dejó **sin commitear** el envío entre la PC y el
  teléfono, que según el usuario ya funciona:
  - `native/src/lib.rs` inicializa el contexto de Android para el DNS de
    hickory; sin eso la app se cerraba;
  - cambios en `Cargo.toml`/`Cargo.lock` nativos, `QuanticWallet`,
    `QuanticVault`, `WalletViewModel`, `Receive` y el `.so` de
    armeabi-v7a.

  **Revisarlos con el usuario antes de commitearlos.**
- 3/11: **la red estuvo parada 4 h.**
  - Qué pasó: el Tor de la semilla .onion murió el 31/10 y XMRig el 1/11 a
    las 10:46. Un minero externo sostuvo la cadena hasta las 03:19 del 3/11.
  - Ya está arriba: XMRig vigilado y Tor relanzados.
  - Arranque automático (con el OK del usuario): cuatro accesos "Zoka - …" en
    `shell:startup` (explorador, túnel, Tor de la semilla, XMRig). Además,
    `tor-seed.cmd` ahora también es vigilado.
- 3/11: **4.0.4 en la rama `zkapriv-v2-motor` del nodo, sin publicar:**
  - `f7153fd8`: el minero CLI se vigila solo (XMRig y nodo) y tiene
    `autostart`, en Windows y Linux. Probado en Windows.
  - `63c4c6e6`: la billetera liviana verifica cada página contra la cabecera
    de su bloque (`zoka_pq_pool::commitment`, igual al consenso por prueba) y
    confirma la cadena contra el checkpoint híbrido (`verify_checkpoint`).
    Probado con el checkpoint real del bloque 3651; pasan 51 pruebas STARK.
  - `docs/SEMILLAS.md` al día: hoy las dos semillas están en la PC; tiene una
    guía para una semilla en un VPS.

  **Pendiente:**
  - el usuario consigue una semilla externa (el 3/11, a la tarde): meterla
    como seed3 en el manifiesto de esta misma 4.0.4;
  - compilar Linux (WSL: `MSYS_NO_PATHCONV=1 wsl -d Debian-D -u root -- bash
    /mnt/c/.../scripts/build-linux-bullseye.sh /mnt/c/Users/mderramus/ZOKA`);
  - armar los paquetes y publicar con OK;
  - instalar la 4.0.4 en las semillas de la PC. ZSilent necesita una 4.0.6
    con el nodo nuevo.
- 3/11: **análisis general** (red, privacidad, poscuántico).
  - La v2 ya es poscuántica en el gasto, las notas, el TLS del P2P (exige
    X25519MLKEM768) y los checkpoints híbridos.
  - Falta para la mainnet: un análisis de solidez cuántica de la prueba STARK
    y una auditoría (hoy la estimación es de 100 bits clásicos o más, y no es
    una auditoría PQ); firmar las releases con ML-DSA; y ocultar el origen
    del envío (sin Tor, la semilla ve la IP de quien manda).
- 3/11, 19:00–20:00 (Claude): **pago lento y saldo escondido en ZSilent.**
  Un pago de ZSilent a ZKAPriv tardó 11 bloques (4001 → 4012) y mientras tanto
  ZSilent mostraba 36.776 ZKA en vez de 5.019.799. Diagnóstico completo en
  `docs/MEMPOOL-ENTRE-PARES.md` de la rama del nodo `arreglo-mempool-entre-pares`
  (worktree `target/nodo-mempool`): el P2P solo empujaba transacciones y el
  único minero, detrás de NAT, dependía de que seed2 lograra llamarlo. Ahora el
  que llama también pide el mempool (`MEMPOOL`/`GET_TX`, anunciado en `Head`).
  ZSilent: rama `arreglo-reserva-y-nonce` de zsilent-core (worktree
  `target/zsilent-arreglo-reserva`): el total suma `reserved_atoms` y el nonce
  u64 ya no rompe "Latest blocks". Además, el nodo suma `GET /transactions/<txid>`
  (pendiente en el mempool o minado en los últimos 720 bloques) y el buscador de
  ZSilent y el de ZokaScan (rama `nonce-exacto`) lo usan: antes ningún pago ni hash
  de bloque se encontraba en la v2. Nada publicado ni instalado.
- 3/11, 20:00–21:00 (Claude): **4.0.5 / 4.0.7 armadas y Home de ZKAPriv.**
  - Nodo 4.0.5 (`v4.0.5` = `7ff77929`) y ZSilent 4.0.7 (`v4.0.7` = `3f1e55f`):
    `main` y etiquetas en GitHub y GitLab; paquetes, MSI y pruebas en
    `docs/RELEASE-4.0.5.md`. **Falta, con OK explícito del usuario** (el
    clasificador frenó `gh release create` y la escritura en los VPS): crear
    las releases, marcar 4.0.4/4.0.6 como reemplazadas, actualizar seed3 y
    seed2, desplegar ZokaScan (`dist/` armado) y zoka.network (rama
    `descargas-4.0.7`), y el anuncio `docs/ANUNCIO-4.0.5-BORRADOR.md`.
  - ZKAPriv (`zkapriv-v2`, sin commitear, encima de los cambios de Codex):
    Home nuevo pedido por el usuario. Barra Wallet · Send · Receive · Activity
    · Settings; Home limpio (ZKAPriv / ZOKA QUANTIC con el botón QR, saldo y
    tarjeta de red con altura/hashrate/sincronización; la actividad solo en su
    pestaña), sin botones de refrescar ni tarjeta "Quantic privacy"; Network &
    Tor como pantalla propia (desde la tarjeta o Settings); escáner con marco,
    línea, tocar para enfocar y linterna. Arreglado volver a Wallet: la barra
    recibía una referencia memorizada a selectTab con la ruta vieja; ahora se
    lee del NavController en cada toque. Respaldo previo de Codex:
    `target/zkapriv-3-review/codex-estado-20261103-2016.patch` y
    `codex-sin-seguimiento-20261103-2016.tar.gz`. Solo lo de Claude:
    `target/zkapriv-3-review/claude-home-20261103.patch`. Instalado en el
    Samsung (variante benchmark, datos conservados).
  - **Varias billeteras en ZKAPriv** (pedido del usuario, hecho el 3/11 a la
    noche, sin commitear): `QuanticVault` guarda una lista (`wallets`) y la
    activa (`active_wallet`). La primera es `main` y conserva las claves y la
    carpeta de antes (`phrase`, `birth`, `address_published`, `files/stark`):
    nada se migra ni se resincroniza. Las demás usan `phrase.<id>`,
    `birth.<id>`, `address_published.<id>`, `name.<id>` y `files/stark-<id>`.
    PIN, biometría y Modo Tor son de la app. `QuanticWallet.switchTo/addWallet/
    removeWallet` toman el candado `busy` (el mismo de sync y send); la
    publicación de la dirección guarda el id con el que empezó. UI: pastilla con
    el nombre arriba del saldo → pantalla Wallets (usar, renombrar, sacar,
    "Create new wallet" con respaldo + verificación + nombre, "Restore with 24
    words"). No se probó con una prueba instrumentada: escribiría en el almacén
    real del teléfono del usuario.
- 4/11, 09:00–10:40 (Claude): **billetera web armada y probada, sin publicar.**
  Detalle en `docs/BILLETERA-WEB.md` de la rama `billetera-web` del nodo
  (`05d46034`, en GitHub y GitLab).
  - Nodo: W1 `crates/zoka-light` (checkpoint híbrido y estampilla, puro); W2/W4
    `crates/zoka-pq-wallet-wasm`; W3 `POST /transactions` y `POST /address`
    en `--public-api`, con cupos por cliente (CF-Connecting-IP) y globales y
    permisos de escritura aparte. `quantic::`: 96 pruebas pasan.
  - Un pago probado en WebAssembly (7,55 s, 1.937.222 bytes) lo aceptó la API
    pública y lo minó un nodo de regtest (pruebas a mano, 3 pasos en el doc).
  - Repo nuevo `zokawallet` (al lado de `zokaexplorer`, solo local, sin
    remotos): React + Vite + TS, 30 pruebas; `scripts/e2e-browser.mjs` lo
    probó en un Chrome sin ventana contra la testnet real (4.448 bloques en
    37 s, sin violaciones de CSP, ningún pedido con las palabras).
  - zoka.network: rama `billetera-web` (`cbdea17`, encima de `zkapriv-3.0.0`)
    con el enlace en el menú y en Download. No desplegada.
  - **Falta, con OK explícito:** nodo 4.0.6 (= 4.0.5 + W3) y seed2; repos
    `zokawallet` en GitHub y GitLab; proyecto Pages `zokawallet` y el dominio
    `wallet.zoka.network` (lo agrega el usuario); prueba con dinero real.
  - ZKAPriv: `zkapriv-v2` ya está commiteada y subida (`e356c24`); el APK
    3.0.0 está armado y espera la prueba de envío del usuario.
- 4/11, 15:30–17:40 (Claude): **rediseño de la billetera web y publicación**,
  con el OK del usuario («ahora me gustó, procedé con todo lo demás»).
  - Billetera web rediseñada como web, estilo ZokaScan (barra de secciones,
    Overview con grillas, tabla y QR, diálogos en Settings, responsive):
    `zokawallet` `main` = `a4cc024`, 33 pruebas, Chrome en 1440 y 390 px.
  - Publicado y verificado (bajado otra vez, hashes OK): nodo **v4.0.5**
    (Latest) y **ZSilent v4.0.7**; 4.0.4 y ZSilent 4.0.6 marcadas como
    reemplazadas. zoka.network desplegada con esas descargas (`8793fa7`).
  - **Nodo v4.0.6** (release de servidor, sin "Latest"): `main` = `c8d793d6`
    + docs `309d5b76`, etiqueta en GitHub y GitLab; binario Linux compilado en
    el VPS 2 (`daf2e738…`), probado ahí con datos temporales sin tocar la
    semilla (sincroniza; preflight de `POST /address` 204 con Content-Type).
  - Billetera en Cloudflare Pages, proyecto `zokawallet` (creado con `--force`
    para que sea Pages clásico): https://zokawallet.pages.dev, encabezados y
    hashes verificados en vivo, e2e contra la copia publicada OK.
  - zoka.network: rama `billetera-web-sobre-4.0.7` (`bc2de00`, sin lo de
    ZKAPriv 3.0.0) con el enlace "Web wallet"; se despliega cuando exista el
    dominio.
  - **Frenado por el clasificador, lo corre el usuario**
    (`scratchpad/comandos-para-vos.ps1`): crear los repos `zokawallet`
    (GitHub público con Actions apagado, GitLab), desplegar ZokaScan
    `056eea8`, instalar 4.0.6 en seed3 y seed2 (respaldo `zoka-4.0.4`) y
    borrar el swap del VPS 2. El dominio `wallet.zoka.network` lo agrega en
    Pages → zokawallet → Custom domains.
  - Después: verificar semillas y api.zokascan.cc 4.0.6, desplegar el enlace
    en zoka.network, prueba con dinero (ZSilent → web → ZKAPriv 3.0.0 de
    prueba `com.zoka.zkapriv.benchmark`), y el anuncio de Discord.
- 4/11, 21:20–22:20 (Claude): **billetera web y ZKAPriv 3.0.0 en vivo.**
  - El usuario agregó `wallet.zoka.network` en Pages (gratis; la sesión de
    wrangler no puede tocar DNS) e instaló la 4.0.6 en seed3 y seed2:
    `api.zokascan.cc` responde 4.0.6, directorio con 6 direcciones cortas.
  - Prueba con dinero del usuario: ZSilent → web → ZKAPriv → ZSilent, bloques
    4789, 4791 y 4809.
  - ZKAPriv **v3.0.0** publicada (`zkapriv` `main` = `01d40ca`): APK rearmado
    sin tres `.so` sobrantes que git ignoraba (guardados en
    `target/zkapriv-3-review/jnilibs-sobrantes-armeabi-v7a/`), misma firma que
    la 2.1.3 (`061376f8…`), SHA-256 `e701a319…`; 2.1.2 marcada como
    reemplazada.
  - zoka.network `main` = `f315785`: descarga de ZKAPriv 3.0.0, guía de
    Android y enlace a la billetera web, verificado en vivo.
  - Anuncio: `docs/ANUNCIO-BILLETERA-WEB-ZKAPRIV-BORRADOR.md` (después del de
    la 4.0.5).
  - **Sigue pendiente del usuario:** repo público `zokawallet` (GitHub y
    GitLab; los enlaces "Source code" apuntan ahí), desplegar ZokaScan
    `056eea8` y borrar el swap del VPS 2 (pasos 1, 3 y 6 de
    `scratchpad/comandos-para-vos.ps1`).
- 4/11, 22:20–23:00 (Claude): **repos y sitios al día.**
  - Auditoría de ramas y etiquetas contra GitHub y GitLab (GitLab por el 443:
    el 22 está cortado). Etiquetas iguales en los dos; subidas las ramas que
    faltaban en un lado (nodo `arreglo-mempool-entre-pares`,
    `etapa5-investigacion`; zokaweb `billetera-web`; zokaexplorer y
    zoka-guard-vault `seguridad-octubre-2026`). Quedan solo locales cuatro
    ramas viejas sin publicar ni mergear: nodo `etapa5-quantic-nodo`; zkapriv
    `envio-sin-cuerpos-perdidos`, `quantic-motor`, `wallet-liviana`.
  - Pie con GitHub, X y Discord (íconos de zoka.network) en la billetera
    (`zokawallet` `fcf109e`, desplegada) y en ZokaScan (`6e8eecf`,
    desplegada: esta vez el clasificador dejó; incluye la búsqueda por txid).
    zokaexplorer `main` avanzado a `explorer-quantic-v2` en los dos remotos.
  - `zokawallet`: proyecto de GitLab creado al subir `main` (privado); el de
    GitHub lo crea el usuario (el clasificador frenó dos veces "Create Public
    Surface"). Remotos ya configurados. Pendiente también: swap del VPS 2.
  - 22:37: el usuario creó `zoka-network/zokawallet` (público, Actions
    apagado, `main` = `fcf109e`) y borró el swap del VPS 2. Falta pasar
    `gitlab.com/zokanetwork/zokawallet` a Public desde el panel.
