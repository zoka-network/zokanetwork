# Nodo 5.1.6: un checkpoint por bloque

**Sin publicar** (rama `firma-cada-bloque`). La pidió el usuario el 7/12/2026:
los depósitos en Bitnex tardaban en acreditarse. No es una actualización de
red: los nodos verifican las firmas y el umbral de los checkpoints, no cada
cuánto llegan, así que la 5.1.6 funciona con los nodos 5.1.0 a 5.1.5 y la
cadena y el consenso no cambian.

## Qué trae

- **La autoridad de 2 de 3 firma cada bloque que ya tiene 3 encima**, en vez
  de los múltiplos de 30 que quedaban 6 por debajo de la punta
  (`COSIGNED_SIGN_INTERVAL = 1`, `COSIGNED_CONFIRMATIONS = 3`). Un pago queda
  `finalized` con 4 confirmaciones, unos 6 minutos después de su primer
  bloque. Antes requería entre 7 y 36 confirmaciones: de 12 a 70 minutos después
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

Bitnex: `82731a8` en `classic-catalog`, encima de `3c17ed2`. Incluye la
corrección local previa de identificadores de depósito de 128 caracteres y
su migración 0037. La acreditación a una confirmación no equivale a finalidad;
los retiros esperan un checkpoint, también si ya estaban en cola. El número
real de confirmaciones se conserva. La prueba cubre bloqueo de otra moneda,
confirmación de una intención creada antes, retiro en cola y crédito único.
No se migró ni se reinició la base/servidor de uso del usuario; aplicar las
migraciones pendientes y reiniciar Bitnex al activar esta versión.

Web: `8bd5244`. Explorador: `32c8192`. Papers 2.8: PDF de 19 y 6 páginas,
texto extraído verificado, rótulos de descarga actualizados. Todo en ramas,
sin despliegue. Registros y respaldo inicial en
`target/cierre-checkpoints-2026-12-07/`.
