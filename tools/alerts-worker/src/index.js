// Alertas de Zoka por correo (decisión del usuario del 10/12): cada 10
// minutos lee /status de cada red y escribe a la casilla del proyecto si la
// autoridad deja de firmar, la cadena se frena o el API no responde. Corre en
// Cloudflare y no en un VPS: avisa también si se cae el servidor del API.

import { EmailMessage } from "cloudflare:email";
import { changed, decide, problems } from "./check.js";
import { rawMessage, subject, text } from "./message.js";

export default {
  async scheduled(_controller, env, ctx) {
    ctx.waitUntil(run(env, Date.now()));
  },
};

async function readStatus(api) {
  try {
    const response = await fetch(`${api}/status`, {
      signal: AbortSignal.timeout(15_000),
      headers: { "Cache-Control": "no-cache" },
    });
    if (!response.ok) return null;
    return await response.json();
  } catch {
    return null;
  }
}

async function send(env, network, mail, nowMs, since) {
  const raw = rawMessage({
    from: env.FROM,
    to: env.TO,
    subjectText: subject(network, mail),
    bodyText: text(network, mail, nowMs, since),
    nowMs,
    id: `${nowMs}.${crypto.randomUUID()}`,
  });
  await env.MAIL.send(new EmailMessage(env.FROM, env.TO, raw));
}

async function run(env, nowMs) {
  for (const network of JSON.parse(env.NETWORKS)) {
    const key = `state:${network.api}`;
    const before = await env.STATE.get(key, "json");
    const status = await readStatus(network.api);
    const failures = status ? 0 : (before?.failures ?? 0) + 1;
    let { state, mail } = decide(before, problems(status, failures, nowMs), failures, nowMs);
    if (mail) {
      try {
        await send(env, network, mail, nowMs, state.since);
      } catch (error) {
        // Sin enviar no cuenta como avisado: la próxima revisión lo intenta de nuevo.
        console.error(`alert mail for ${network.name} failed: ${error}`);
        state = { ...(before ?? { keys: [], since: null, mailed: null }), failures };
      }
    }
    if (changed(before, state)) await env.STATE.put(key, JSON.stringify(state));
  }
}
