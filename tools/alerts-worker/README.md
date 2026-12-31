# Alertas de Zoka por correo

Un Worker de Cloudflare que cada 10 minutos lee `/status` de cada red y
escribe a la casilla del proyecto cuando:

- **la autoridad no firma:** el último checkpoint quedó más de 15 bloques
  atrás de la cadena (Bitnex frena los retiros mientras tanto);
- **la cadena se frenó:** más de 40 minutos sin bloque nuevo;
- **el API no responde:** dos revisiones seguidas;
- **los premios no salen:** el servicio de los premios (`rewards/` de zokaweb)
  lleva más de 45 minutos sin poder pagar.

Manda un correo cuando aparece el problema, lo repite cada 6 horas mientras
sigue y manda otro cuando se resuelve. Corre en Cloudflare, no en un VPS, así
que avisa también si se cae el servidor del API. Lo decidió el usuario el
10/12/2026.

## Probar

```text
npm test
```

## Desplegar (una vez, con la cuenta de Cloudflare de Zoka)

1. En `zoka.network` → Email → Email Routing: activarlo (agrega los registros
   MX y SPF; el dominio no recibía correo) y agregar `zokanetwork@proton.me`
   como dirección de destino. Llega un correo con un enlace de confirmación.
2. `npx wrangler kv namespace create zoka-alertas` y poner el id en
   `wrangler.toml`.
3. `npx wrangler deploy`.
4. Probar el aviso con `npx wrangler dev --test-scheduled` y
   `curl "http://localhost:8787/__scheduled?cron=*/10+*+*+*+*"`.

Para la mainnet se suma su API en `NETWORKS`. Con el servicio de los premios
instalado, también la suya:
`{"name":"Premios de la Season 1","api":"https://api.zoka.network/rewards"}`.
