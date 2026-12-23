# Mainnet: lo que hacés vos, paso a paso

Escrita el 23/12/2026 para el dueño del proyecto. Junta en un solo lugar lo que
el tablero «Camino al génesis» marca como «vos» o «juntos». Todo lo demás lo
prepara Claude. Cada paso dice cuánto lleva y qué tenés que tener a mano.

Reglas que valen para todo:

- **Las frases de 24 palabras van solo en papel.** Nunca en la PC con
  conexión, en fotos, en la nube ni en un chat, tampoco en uno con Claude.
- **Las contraseñas y los archivos cifrados van en medios distintos,** por
  ejemplo dos pendrives que se guardan en lugares separados.
- Lo único que se comparte es lo público: direcciones, claves de vista y las
  entradas públicas de la autoridad.

## 1. Copia de la clave del APK de la mainnet (1 minuto)

En PowerShell, dentro de la carpeta `zkapriv`:

```powershell
.\scripts\clave-apk-mainnet.ps1 -Respaldar
```

Te pide una contraseña para el respaldo y lo deja en D:. Anotá esa
contraseña en papel. Sin esta clave, ZKAPriv de la mainnet no se puede
actualizar nunca.

## 2. Decisiones que esperan tu respuesta

Se contestan con una palabra en el chat. El tablero tiene la propuesta de
cada una.

- **T1:** que la clave de vista de la tesorería vea todos los gastos («A» o
  «B»).
- **Los nombres de ZokaScan y de la billetera web de la mainnet.**
- **Los montos del programa de recompensas.**
- **El día L,** cuando el ensayo 3 salga sin fallas.
- **El anuncio:** leerlo y aprobarlo (`docs/ANUNCIO-MAINNET.md` en la rama
  `papers-3.0` de zoka.network).

## 3. Práctica del premine en el ensayo 3 (20 minutos, cuando quieras)

El ensayo 3 es una mainnet de prueba que se tira después. Sus billeteras son
descartables y están en `C:\tmp\zoka-ensayo3\billeteras`. La idea es que hagas
con tus manos lo mismo que el día L, para que nada te sorprenda:

1. Mirá el saldo de «desarrollo» (el premine del ensayo):

   ```text
   cd C:\tmp\zoka-ensayo3
   zoka.exe quantic-pq-wallet balance --network mainnet --dir billeteras --name desarrollo --password-file billeteras\clave.txt --api http://127.0.0.1:9250
   ```

2. Mandá 500.000 a «liquidez», como el día L va a la billetera de operaciones:

   ```text
   zoka.exe quantic-pq-wallet send --network mainnet --dir billeteras --name desarrollo --password-file billeteras\clave.txt --api http://127.0.0.1:9250 --to ZQ3dAAPXFhELypa8RzFw9mrK2J4UEYbyCpP86YFcuiFsr92bKL7nU6gZe9rDG5h --amount 500000 --memo "práctica del día L"
   ```

3. Esperá un bloque (unos 2 minutos) y mirá la página Tesorería del ensayo:
   el movimiento aparece en Desarrollo, y el circulante sube.

Si algo de esto te resulta confuso, es justo lo que hay que arreglar antes de
la ceremonia: avisame.

## 4. La ceremonia de claves (unos 20 minutos, juntos)

Se hace en la fase 4, con el binario de la release que esté publicada. Yo
corro las claves de los dos VPS. Vos hacés la de la PC y los respaldos:

1. Yo: `-Paso clave` en los dos VPS. Las claves se crean y se cifran allá, y
   a la PC solo vuelven sus partes públicas.
2. Vos, en una consola nueva de la PC:

   ```text
   zoka quantic-pq-node authority-keygen --network mainnet --authority C:\zoka-autoridad-mainnet --label zoka-pc > C:\zoka-autoridad-pc-publica.json
   set ZOKA_AUTHORITY_PASSWORD=<una contraseña larga que anotás en papel>
   zoka quantic-pq-node authority-encrypt --authority C:\zoka-autoridad-mainnet
   ```

3. Vos: enchufás dos pendrives y yo corro `-Paso respaldo`:
   - en el primero, los archivos cifrados de los dos VPS y de la PC;
   - en el segundo, las contraseñas.

   Los guardás en lugares distintos.
   El primer comando deja la parte pública de tu clave en
   `C:\zoka-autoridad-pc-publica.json` (la privada queda en la carpeta y nunca
   sale de ahí).
4. Yo: armo el archivo de autoridad de la mainnet con las tres partes
   públicas (`scripts/mainnet-ceremonia.py autoridad`, que rechaza claves de
   ensayo o repetidas), compilo y corro las pruebas.

## 5. Las cinco billeteras (unos 40 minutos, sin conexión)

Son Desarrollo (recibe el premine), Liquidez, Comunidad, Operaciones y la del
pool.

1. Bajá la release de zoka.exe en un pendrive y verificala con
   `zoka release verify`.
2. **Desconectá la PC de internet** (cable y wifi) antes de seguir.
3. Por cada billetera:

   ```text
   zoka quantic-pq-wallet new --network mainnet --dir E:\tesoreria --name desarrollo
   ```

   El comando te muestra la frase **una sola vez**: la copiás en papel, con el
   nombre de la billetera arriba, y la revisás palabra por palabra.
4. Por Desarrollo, Liquidez y Comunidad, sacá la clave de vista completa:

   ```text
   zoka quantic-pq-wallet show-view-key --network mainnet --dir E:\tesoreria --name desarrollo
   ```

5. Pasá a un archivo de texto en el pendrive solo lo público:
   - la dirección completa `ZQKEY…` de Desarrollo, que va en el génesis;
   - las tres claves de vista, que van en la página Tesorería;
   - las direcciones `ZQ…` de Operaciones y del pool.
6. Apagá la PC antes de reconectarla. La carpeta `E:\tesoreria` (las
   billeteras cifradas) se guarda sin conexión.

Con ese archivo armo el de la tesorería (`scripts/mainnet-ceremonia.py tesoreria`) y el génesis.

## 6. La semana antes del día L

- Aprobar el anuncio.
- Mandar el aviso a SafeTrade y a Blockspot, con el borrador que te preparo y
  la moneda que pasa a llamarse ZOKA.
- Elegir el día y la hora de apertura.

## 7. El día L

Me das el OK y corro el guion: minar el bloque 1, fijar el hash y la hora,
compilar, firmar, publicar, encender las semillas y la autoridad, y los
controles. Lo único que hacés vos es abrir ZSilent de la mainnet con la clave
de autoridad de la PC cuando te lo pida.
