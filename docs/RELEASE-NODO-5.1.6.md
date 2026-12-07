# Nodo 5.1.6: un checkpoint por bloque

**Publicada y activa el 7/12/2026** (`v5.1.6`, Latest; ZSilent 5.1.8). La pidió el usuario el 7/12/2026:
los depósitos en Bitnex tardaban en acreditarse. No es una actualización de
red: los nodos verifican las firmas y el umbral de los checkpoints, no cada
cuánto llegan, así que la 5.1.6 funciona con los nodos 5.1.0 a 5.1.5 y la
cadena y el consenso no cambian.

## Qué trae

- **La autoridad de 2 de 3 firma cada bloque que ya tiene 3 encima**, en vez
  de los múltiplos de 30 que quedaban 6 por debajo de la punta
  (`COSIGNED_SIGN_INTERVAL = 1`, `COSIGNED_CONFIRMATIONS = 3`). Un pago queda
  `finalized` con 4 confirmaciones si al menos dos autoridades actualizadas
  coinciden y están conectadas: unos 6 minutos después de su primer bloque.
  Antes requería entre 7 y 36 confirmaciones: de 12 a 70 minutos después
  de minarse, unos 41 de promedio. Es una estimación, no un plazo máximo.
- **Cada nodo guarda menos checkpoints:** el vigente y, por altura, los de las
  alturas múltiplos de 30. Con uno por bloque, guardarlos todos sumaría unos
  10 MB por día. Los nodos viejos los guardan todos hasta que se actualizan.
- **Persistencia resistente a cortes:** vigente, índice, poda y parciales se
  guardan atómicamente; la última altura propia se sincroniza a disco antes
  de publicar una firma, y nunca retrocede.
- Una autoridad de una sola clave (redes locales de prueba) sigue con 30 y 6.
- Diseño y pruebas: «Una firma por bloque» en
  [CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md). La guía para
  exchanges ([EXCHANGE-INTEGRATION.md](EXCHANGE-INTEGRATION.md), sección 6) da
  los tiempos nuevos y cómo acreditar en dos etapas.

## Despliegue

Alcanza con que dos de las tres claves firmen con la cadencia nueva:

1. **Los dos VPS** (claves 1 y 2) pasan a la 5.1.6 con
   `scripts\vps-actualizar-binario.ps1`. Desde ahí la red tiene un checkpoint
   por bloque, aunque la PC siga con ZSilent 5.1.7: sus firmas de los
   múltiplos de 30 quedan por debajo del vigente y no hacen falta.
2. **ZSilent 5.1.8** lleva el nodo 5.1.6 a la PC (clave 0). Hasta entonces, si
   se cae un VPS, la PC y el otro solo coinciden en los múltiplos de 30 y la
   red puede volver a la cadencia anterior cuando coinciden las firmas.
   Si la clave nueva saltó esa altura, se espera otra coincidencia.

## Bitnex

En el mismo pedido, Bitnex acredita un depósito de Zoka en su primer bloque,
con 1 confirmación (unos 2 minutos), y desde ahí se puede operar. La cuenta no
retira nada, de ninguna moneda, hasta que el depósito queda final (commit
`3c17ed2` del repo del exchange). Si un depósito acreditado se cae de la
cadena, espera a que vuelva. Si un checkpoint cubre la altura donde estaba,
abre un incidente para que un operador lo revierta. No depende de la 5.1.6:
con la 5.1.6 se esperan unos 6 minutos después del primer bloque si hay
quórum. Se quitó el atajo que habilitaba retiros con 20 confirmaciones sin
checkpoint. La interfaz muestra el criterio real y el número de confirmaciones
real; las transferencias en cola también esperan. El riesgo de operar antes
de finalidad para el exchange y las contrapartes está explicado en la guía.

## Revisión y validación de Codex (7/12)

Código del nodo: `df07409` en `firma-cada-bloque`. Cambios encontrados y
completados: persistencia atómica y durable, prohibición de retroceder la
altura propia, recuperación del ancla aun si falta su índice, pruebas de
firmas tardías de una versión anterior y de checkpoints consecutivos.
No se simuló un corte eléctrico físico: se comprobó reapertura de RocksDB,
y se usa la escritura atómica con sincronización explícita del WAL.

| Verificación | Resultado |
| --- | --- |
| Checkpoints del nodo | 47 aprobadas |
| Módulos Quantic del nodo | 112 aprobadas; 3 ignoradas |
| Almacenamiento | 34 aprobadas |
| Bitnex completo | 305 aprobadas, 17 omitidas por requerir PostgreSQL externo; una prueba de persistencia excedió 30 s durante compilaciones concurrentes |
| Persistencia de Bitnex, aislada | 2 aprobadas en 16,37 s; incluye la que había vencido |
| Bitnex: tipos y compilación web/API | aprobados |
| zoka.network | 17 pruebas y build aprobados |
| ZokaScan | 21 pruebas y build aprobados |
| ZSilent | batería normal aprobada y 2 pruebas E2E aprobadas con el nodo 5.1.6 |
| Windows 5.1.6 | ambos ejecutables compilados; ZIP con hashes internos comprobados |
| P2P Windows contra testnet | checkpoint 18.420 aceptado y 2 bloques importados a una carpeta temporal; corte intencional por `--max-blocks 2`, no sincronización completa |

Las baterías del nodo son subconjuntos con algunas pruebas compartidas; no
sumarlas como si fueran casos únicos. La batería Rust se compiló antes de
cambiar la etiqueta 5.1.5 a 5.1.6 y de quitar cambios de formato ajenos; la
lógica probada coincide con la fuente de los ejecutables. Los manifests y
los tres archivos Rust modificados coinciden por SHA-256 entre Windows y
el archivo de fuentes enviado a Linux.

Linux se construye en el entorno Debian 11 del VPS2, aislado del nodo en
servicio. WSL no pudo arrancar. Se reutilizan las bibliotecas estáticas de
RocksDB 8.1.1 y Snappy del mismo entorno: los bindings nuevos y anteriores
coinciden byte por byte. Los hashes y la comparación quedan en
`linux-native-cache.log`; no es una compilación desde un caché vacío.
La recompilación inicial de C++ se detuvo deliberadamente para usar ese
caché verificado. La compilación terminó (11 min 29 s); el binario pide
glibc 2.30 y, en una carpeta temporal del VPS2, aceptó el checkpoint vivo
18.420 e importó dos bloques iguales a los de Windows
(`linux-candidate-checks.log`). Al revisar el trabajo de Codex quedaban dos
montajes del chroot (`/dev` y las fuentes); se desmontaron, sin procesos
que los usaran y con la semilla del VPS2 activa.

Bitnex: `82731a8` en `classic-catalog`, encima de `3c17ed2`. Incluye la
corrección local previa de identificadores de depósito de 128 caracteres y
su migración 0037. La acreditación a una confirmación no equivale a finalidad;
los retiros esperan un checkpoint, también si ya estaban en cola. El número
real de confirmaciones se conserva. La prueba cubre bloqueo de otra moneda,
confirmación de una intención creada antes, retiro en cola y crédito único.
No se migró ni se reinició la base/servidor de uso del usuario; aplicar las
migraciones pendientes y reiniciar Bitnex al activar esta versión.

Corrección posterior, `6fe27a7`: la conciliación diaria de depósitos marcaba
como problema todo depósito de Zoka confirmado con menos de 20
confirmaciones. Con la finalidad por checkpoint eso es lo normal (4 con la
5.1.6), así que para Zoka la conciliación ya no compara confirmaciones: solo
exige un asiento contable por depósito acreditado o confirmado. Las demás
monedas siguen exigiendo sus confirmaciones. La prueba del checkpoint ahora
corre también la conciliación; pruebas de Zoka (10) y del libro (20)
aprobadas, tipos aprobados.

Web: `8bd5244`. Explorador: `32c8192`. Papers 2.8: PDF de 19 y 6 páginas,
texto extraído verificado, rótulos de descarga actualizados. Todo en ramas,
sin despliegue. Registros y respaldo inicial en
`target/cierre-checkpoints-2026-12-07/`.

## Paquetes locales

| Archivo | SHA-256 |
| --- | --- |
| `zoka-cli-miner-5.1.6-windows-x64.zip` | `667d5e4677843f890cf8f278b186b4572b9e1edcf01cf52cf092dea504e87d78` |
| `zoka.exe` 5.1.6 | `401cac94f152cd3a66f91a34a1fcaf2c8ee6b66d60663d31b6458039f27998bc` |
| `zokahd.exe` 5.1.6 | `90f35d32670116707528531eef5607b76b3869ded84d0f443ed04bcba915547f` |
| `zoka-5.1.6-linux-x64` | `c28c81292775d5694db81a4f5f6ace529de99aaa054b732524ccaa1915180d1f` |
| `zoka-cli-miner-5.1.6-linux-x64.tar.gz` | `09807e46cda0fc95b0489d33fe956631e0334fcf82dfe877803859db70d69c77` |
| `ZSilent-Core-5.1.8.msi` | `b5bf42109bc2e688f42505cd79d63817d5336897392c6819382c0c2346fc6fd6` |

Nodo/minero: `target/cli-miner/5.1.6/`. Los tres archivos de la release del
nodo, con un `SHA256SUMS.txt` común firmado (`.sig`) y verificado con
`zoka release verify`, están en `target/cli-miner/5.1.6/publish/`; el
`SHA256SUMS.txt` suelto de la carpeta de arriba solo cubre el ZIP y no se
sube. MSI, sumas y firma:
`target/cierre-checkpoints-2026-12-07/zsilent-5.1.8/publish/`.
MSI extraído con instalación administrativa en una carpeta temporal (no
instalado en la PC); sus `zoka.exe`, `zokahd.exe` y `tor.exe` coinciden con
los binarios comprobados. Firma híbrida del MSI verificada con
`zoka release verify`; huella de la clave de releases `61c2afa5…`.

## Activación (7/12, con el OK del usuario)

El usuario aprobó los seis pasos («ve por todo sin dejar nada pendiente»).

1. **Releases publicadas, Latest y firmadas.** Nodo `v5.1.6` = `fabf6aec`
   (`main` en GitHub y GitLab), con los dos binarios de Linux, el ZIP de
   Windows y `SHA256SUMS.txt` + `.sig`; tamaños comprobados por la API y
   sumas descargadas iguales a las locales. ZSilent `v5.1.8` = `f0144c5`
   (`main` de zsilent-core en GitHub y GitLab), con MSI, manifiesto y sumas
   firmadas. Las 5.1.5 y 5.1.7 llevan la nota «Superseded».
2. **VPS 1 y 2: de la 5.1.4 a la 5.1.6** con el script; las dos semillas
   volvieron como autoridad. La 5.1.4 quedó en `/usr/local/bin/zoka-5.1.4`.
3. **ZSilent 5.1.8 instalada en la PC** (estaba cerrada): `msiexec /passive`
   con salida 0, `zoka.exe` y `zokahd.exe` instalados iguales a los de la
   tabla, y reabierta con `explorer.exe`. Su nodo quedó al día, autoridad,
   con el Stratum en el 3333.
4. **Cadencia comprobada en la red:** con la altura en 18.448 el checkpoint
   vigente era el 18.445; después 18.447, 18.450, 18.451 y 18.452, cada uno
   3 bloques por debajo de la punta. Antes era el 18.420 (múltiplo de 30).
5. **Sitios publicados:** zoka.network `8bd5244` (descargas 5.1.6/5.1.8 y
   papers 2.8; bundle `index-BIHB33m4.js` y PDF en vivo iguales a los
   locales) y ZokaScan `32c8192` (`index-DJ8tvMNn.js` en vivo). Los dos con
   `main` en GitHub y GitLab.
6. **Bitnex activado:** copia de la base en
   `apps/api/.data/respaldo-alamedacex-antes-0036-20261207` (560 MB, igual
   al original); migraciones 0036 y 0037 aplicadas (Zoka con
   `credit_confirmations = 1`; los 38 depósitos existentes siguen
   `confirmed`). Su nodo pasó a la 5.1.6 publicada (`0d4e527`, firma de la
   release verificada, en `bin-5.1.6`; la 5.1.5 queda para volver con
   `ZOKA_EXE`). Nodo (9170), billetera (18090) y servidor (3001/5180)
   abiertos en ventanas visibles; la billetera dijo «in sync» en 18.457
   con checkpoint 18.454. La prueba de depósito con fondos la hace el
   usuario.

Aviso de Discord: preparado, sin enviar (`discord-bot/notice.release-node-5.1.6.json`,
`draft: true`). El borrador para SafeTrade (`safetrade-mensaje.md`, fuera de
git) se actualizó a la cadencia nueva y a la release 5.1.6.

Volver a binarios anteriores no requiere reiniciar la cadena ni borrar
datos. La cadencia vuelve a depender de las alturas que esos firmantes
compartan. Los checkpoints ya aceptados se conservan.
