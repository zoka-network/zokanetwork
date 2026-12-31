// Qué está mal en una red, a partir de su /status. Sin red ni Cloudflare:
// lo prueban las pruebas de Node (`node --test`).

/** Límites: pensados para bloques de 120 s y un checkpoint por bloque (5.1.6). */
export const LIMITS = {
  /** Bloques que la cadena puede adelantarse al último checkpoint firmado. */
  checkpointLagBlocks: 15,
  /** Minutos sin bloque nuevo: unos 20 bloques esperados. */
  stalledMinutes: 40,
  /** Revisiones seguidas sin respuesta del API antes de avisar (10 min cada una). */
  unreachableChecks: 2,
  /** Cada cuánto se repite el aviso mientras el problema sigue. */
  remindHours: 6,
};

/**
 * Los problemas de una revisión. `status` es el JSON de /status, o null si el
 * API no respondió; `failures` cuenta las revisiones seguidas sin respuesta,
 * esta incluida. Cada problema tiene una clave (para saber si es nuevo) y un
 * texto para el correo. Null: una sola revisión sin respuesta no dice nada,
 * ni que haya un problema ni que se haya resuelto.
 */
export function problems(status, failures, nowMs, limits = LIMITS) {
  if (!status) {
    return failures >= limits.unreachableChecks
      ? [{ key: "unreachable", text: `El API no responde desde hace ${failures} revisiones (unos ${failures * 10} minutos).` }]
      : null;
  }
  // El servicio de los premios, y no una cadena: él mismo dice si se atrasa.
  if ("delayed" in status) {
    return status.delayed
      ? [{ key: "rewards", text: "Los premios no salen desde hace más de 45 minutos. El motivo está en `journalctl -u zoka-rewards`, en el VPS 1." }]
      : [];
  }
  const found = [];
  const height = Number(status.height ?? 0);
  const signed = Number(status.checkpoint?.height ?? 0);
  if (height - signed > limits.checkpointLagBlocks) {
    found.push({
      key: "checkpoint",
      text:
        `La autoridad no firma: el último checkpoint es del bloque ${signed} y la cadena va por el ${height}. ` +
        "Mientras siga así, Bitnex frena los retiros.",
    });
  }
  const tipSecs = Number(status.tip_timestamp ?? 0);
  const minutes = tipSecs ? Math.floor((nowMs / 1000 - tipSecs) / 60) : 0;
  if (minutes > limits.stalledMinutes) {
    found.push({ key: "stalled", text: `No hay bloques nuevos desde hace ${minutes} minutos (último: ${height}).` });
  }
  return found;
}

/**
 * Qué hacer con lo que se vio. `before` es lo guardado de la revisión anterior
 * (`{ keys, since, mailed, failures }`, o null la primera vez). Devuelve el
 * estado nuevo y, si corresponde, el correo: al aparecer un problema, cada
 * `remindHours` mientras sigue, y uno al resolverse.
 */
export function decide(before, found, failures, nowMs, limits = LIMITS) {
  if (found === null) {
    return { state: { ...(before ?? { keys: [], since: null, mailed: null }), failures }, mail: null };
  }
  const keys = found.map((p) => p.key).sort();
  const was = before?.keys ?? [];
  const state = { keys, since: before?.since ?? null, mailed: before?.mailed ?? null, failures };
  if (keys.length === 0) {
    const mail = was.length > 0 ? { kind: "resolved", problems: [] } : null;
    return { state: { keys, since: null, mailed: mail ? nowMs : state.mailed, failures }, mail };
  }
  const isNew = keys.some((key) => !was.includes(key));
  if (isNew) state.since = state.since && was.length > 0 ? state.since : nowMs;
  const remind = !isNew && state.mailed !== null && nowMs - state.mailed >= limits.remindHours * 3_600_000;
  if (isNew || remind) {
    state.mailed = nowMs;
    return { state, mail: { kind: isNew ? "alert" : "reminder", problems: found } };
  }
  return { state, mail: null };
}

/** Si el estado cambió y hay que guardarlo (KV gratis: pocas escrituras por día). */
export function changed(before, state) {
  return JSON.stringify(before ?? null) !== JSON.stringify(state);
}
