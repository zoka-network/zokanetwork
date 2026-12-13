# Manuales de operación de Zoka Quantic

Escrito el 10/12/2026, con el nodo 5.2.0. Es la lista «Manuales de operación»
de la etapa 4 de [HOJA-MAINNET.md](HOJA-MAINNET.md). Sirve para la testnet de
hoy y para la mainnet: cambian las direcciones de los servidores, el puerto del
API (9140 en la testnet, 9240 en la mainnet) y el archivo de la autoridad.

Reglas para todos los casos:

- **Nunca borrar la base de un nodo** para arreglarlo. Se renombra la carpeta y
  se guarda hasta que el nodo nuevo esté al día.
- **Nunca reiniciar la cadena.** Todo cambio de reglas va por altura
  ([actualizar por altura](#3-actualizar-por-altura)).
- **Nunca firmar a mano un hash que no sea de un bloque real** (ver
  [CHECKPOINTS-AUTORITATIVOS.md](CHECKPOINTS-AUTORITATIVOS.md), «Corregir a
  mano»).
- Cada correo de alerta (`[Zoka] Alerta en …`) dice cuál de estos casos es.

Acceso a un VPS:

```text
ssh -p 2222 -i ~/.ssh/zoka_vps -o UserKnownHostsFile=~/.ssh/known_hosts_zoka_vps root@<IP>
```

En cada VPS el nodo es el servicio `zoka-seed`, con la base en
`/var/lib/zoka-seed`. El estado de una red se ve en `GET /status` de su API:
`height` es la punta, `checkpoint.height` el último checkpoint y
`tip_timestamp` la hora del último bloque.

## 1. Recuperar una semilla

**Síntoma:** el correo dice «el API no contesta» o una semilla no aparece en
los pares de los demás nodos.

1. **¿Está prendido?** En el VPS: `systemctl status zoka-seed` y
   `journalctl -u zoka-seed -o cat --no-pager --since "30 min ago"`.
2. **Si se cayó**, `systemctl restart zoka-seed` y volver a mirar el registro.
   Si vuelve a caerse con el mismo error, seguir con el paso 4.
3. **Si está prendido pero no avanza**, comparar su punta con la de otro nodo
   (`/status` de los dos). Si quedó en otra rama por debajo de un checkpoint,
   se reorganiza solo cuando baja la rama correcta: esperar unos minutos antes
   de tocar nada.
4. **Base dañada:** detener el servicio, renombrar la base y arrancar de
   nuevo. Se sincroniza desde los pares (la testnet entera, unos 20.700
   bloques, tardó 15 minutos el 10/12):

   ```text
   systemctl stop zoka-seed
   mv /var/lib/zoka-seed /var/lib/zoka-seed.danada-AAAAMMDD
   install -d -o zoka -g zoka /var/lib/zoka-seed
   ```

   Antes de arrancar, volver a poner en la carpeta nueva lo que no es la
   cadena: la identidad del nodo y, si el VPS es autoridad, su clave cifrada.
   Están en la carpeta renombrada; mirar qué archivos tiene antes de copiar.
   Después, `systemctl start zoka-seed`.
5. **VPS perdido** (Contabo lo borró, o no arranca): uno nuevo con
   `scripts/vps/semilla-vps.sh` y el binario con
   `scripts/vps-actualizar-binario.ps1`. Si era autoridad, su clave se perdió
   con él: es el caso 2.
6. **Comprobar:** `/status` contesta, la punta es la de los demás y, si es
   autoridad, el checkpoint sigue avanzando (un correo `[Zoka] Resuelto en …`
   lo confirma).

Mientras una semilla está caída, la red sigue: hay otra semilla, los relays y
los nodos de los usuarios. Si es una de las dos autoridades de un VPS, quedan
dos de tres (la PC y el otro VPS), que alcanzan para firmar.

## 2. Una clave de autoridad perdida o comprometida

La autoridad es de 2 de 3: dos claves cualesquiera firman un checkpoint, y una
sola no alcanza.

**Perdida** (se rompió el disco, se borró el VPS, nadie la robó):

1. La red sigue con las otras dos. Que ninguna de las dos se caiga mientras
   dura el arreglo: si cae otra, no hay checkpoints (caso 4).
2. Si hay respaldo, restaurarla en la máquina nueva:
   - **la PC (Windows):** «Restore encrypted backup» de ZSilent, o
     `zoka quantic-pq-node authority-restore`;
   - **un VPS (Linux):** `authority-restore` no sirve, porque protege la
     clave con la cuenta de Windows, que Linux no tiene. Se vuelven a poner
     los dos archivos cifrados (`checkpoint-authority.key` y
     `checkpoint-authority-mldsa.key`) en `/var/lib/zoka-authority`, con
     permisos `0700` y dueño `zoka`, y la misma contraseña en
     `/root/zoka-authority.env`.

   Fin.
3. Si no hay respaldo, crear una clave nueva con `quantic-pq-node
   authority-keygen` y sumarla con una rotación por altura
   (CHECKPOINTS-AUTORITATIVOS.md, «Rotar una clave por altura»):
   - en `rotations` del archivo de autoridad, el conjunto entero desde una
     altura con margen (unas dos semanas: unos 10.000 bloques), con la clave
     nueva en lugar de la perdida;
   - publicar la versión y actualizar todo antes de esa altura (caso 3).

**Comprometida** (alguien más la puede tener):

1. Una sola clave robada no firma nada: hacen falta dos. Pero si cae otra,
   el ladrón ya tiene dos. Es urgente.
2. Rotarla igual que una perdida, con menos margen: lo que tarden los
   exchanges y las semillas en actualizar (por ejemplo dos o tres días).
3. Mientras tanto, vigilar los checkpoints: uno que nadie del equipo firmó
   sobre un bloque que ninguna semilla tiene es la señal de que tienen dos
   claves. En ese caso, avisar en Discord y a los exchanges que frenen los
   depósitos hasta que salga la versión con la rotación.

**Dos claves perdidas:** ya no se firma nada (caso 4) hasta que salga una
versión con un conjunto nuevo. Por eso las claves de la mainnet tienen
respaldo fuera de línea (D5).

## 3. Actualizar por altura

Así se hizo la prueba v4 (25/11, bloque 10.000 de la testnet) y así se hace
todo cambio de reglas: la coinbase de varias salidas, una rotación de la
autoridad, la comisión según la ocupación.

1. **El código:** la regla nueva depende de la altura, con la de la testnet en
   `None` hasta la release (como `TESTNET_COINBASE_OUTPUTS_HEIGHT`). En regtest
   se activa en un bloque bajo, para que las pruebas pasen por los dos lados.
2. **Las apps:** ver si ZKAPriv y la billetera web aplican la regla. Si la
   aplican, hay que publicarlas con el motor nuevo antes de la altura, como en
   la v4. Si solo la aplican los nodos, alcanza con los nodos y ZSilent.
3. **La altura:** con margen para que todos actualicen. Para la testnet
   alcanza un día; en la mainnet, dos semanas (unos 10.000 bloques). Se fija
   en el código y se publica la versión con la fecha estimada.
4. **Antes de la altura**, en este orden:
   - los dos VPS (`vps-actualizar-binario.ps1`), el explorador y la PC;
   - avisar a los exchanges que listan ZOKA (hoy SafeTrade) con la versión y
     la altura, y actualizar el nodo de Bitnex, el exchange de prueba;
   - ZSilent, y si hace falta ZKAPriv y la billetera web;
   - el anuncio en Discord, que manda el usuario.
5. **En la altura:** mirar que el primer bloque nuevo pase en las semillas y
   en el explorador, y que siga habiendo checkpoints. En la v4, el primer pago
   v4 fue el del bloque 10.642.
6. **Si un nodo no actualizó**, rechaza el primer bloque con la regla nueva y
   se queda atrás: no sigue otra cadena por su cuenta, porque los checkpoints
   la contradicen. Al actualizarlo, alcanza a la red.

Primero siempre en la testnet; en la mainnet, recién cuando la testnet pasó
la altura sin problemas.

## 4. La autoridad se frenó y los exchanges esperan

**Síntoma:** el correo dice «La autoridad no firma: el último checkpoint es
del bloque X y la cadena va por el Y». Los depósitos no quedan `finalized`, y
un exchange que retira solo con checkpoint (como Bitnex, el de prueba) frena
los retiros hasta que lo haya.

1. **¿Cuántas autoridades firman?** Se necesitan dos. Mirar el registro de
   cada una (los dos VPS con `journalctl -u zoka-seed`, la PC en ZSilent o en
   su nodo). Una autoridad no firma si está sincronizando, si no tiene pares o
   si un par le anuncia una punta más alta.
2. **Si una está caída**, levantarla (caso 1). Con dos andando, el checkpoint
   vuelve a la punta menos 3 en el ciclo siguiente (cada 10 segundos), y las
   firmas parciales viajan entre ellas solas.
3. **Si las tres andan y no firman**, comparar sus puntas:
   - si están en ramas distintas, esperar a que se reorganicen (el
     checkpoint vigente manda);
   - si una sigue una rama equivocada por encima del último checkpoint, ver
     «Corregir a mano» en CHECKPOINTS-AUTORITATIVOS.md.
4. **Si no se arregla en una hora**, avisar a los exchanges y en Discord: «los
   depósitos se acreditan tarde; los fondos están seguros». Los pagos se
   siguen minando: solo falta la firma que los da por finales.
5. **Al volver:** el correo `[Zoka] Resuelto en …` llega solo. Confirmar en
   Bitnex, el exchange de prueba, que los depósitos pendientes se acreditaron
   y que los retiros salieron: si ahí anda, anda para los demás.

Un exchange que no quiera esperar puede acreditar por confirmaciones en vez
de checkpoints. Es su decisión y su riesgo; la guía para exchanges explica las
dos formas.
