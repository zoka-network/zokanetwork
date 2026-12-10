// El correo de un aviso, como texto RFC 5322 listo para `EmailMessage`.

const KINDS = {
  alert: (name) => `[Zoka] Alerta en ${name}`,
  reminder: (name) => `[Zoka] Sigue la alerta en ${name}`,
  resolved: (name) => `[Zoka] Resuelto en ${name}`,
};

function utc(nowMs) {
  return new Date(nowMs).toISOString().replace("T", " ").slice(0, 16) + " UTC";
}

export function subject(network, mail) {
  return KINDS[mail.kind](network.name);
}

export function text(network, mail, nowMs, since = null) {
  const lines = [];
  if (mail.kind === "resolved") {
    lines.push(`${network.name} volvió a la normalidad (revisión del ${utc(nowMs)}).`);
  } else {
    const from = mail.kind === "reminder" && since ? `, desde el ${utc(since)}` : "";
    lines.push(`${network.name} tiene un problema (revisión del ${utc(nowMs)}${from}):`, "");
    for (const problem of mail.problems) lines.push(`- ${problem.text}`);
  }
  lines.push("", `API: ${network.api}/status`);
  if (network.explorer) lines.push(`Explorador: ${network.explorer}`);
  if (mail.kind !== "resolved") {
    lines.push("", "Este aviso se repite cada 6 horas mientras siga el problema, y llega otro cuando se resuelva.");
  }
  return lines.join("\n");
}

function base64(textValue) {
  const bytes = new TextEncoder().encode(textValue);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

/** Texto con acentos en un encabezado: palabra codificada (RFC 2047). */
function header(value) {
  return /^[\x20-\x7e]*$/.test(value) ? value : `=?UTF-8?B?${base64(value)}?=`;
}

export function rawMessage({ from, to, subjectText, bodyText, nowMs, id }) {
  const body = base64(bodyText).replace(/.{1,76}/g, "$&\r\n");
  return [
    `From: Zoka alertas <${from}>`,
    `To: <${to}>`,
    `Subject: ${header(subjectText)}`,
    `Date: ${new Date(nowMs).toUTCString()}`,
    `Message-ID: <${id}@zoka.network>`,
    "MIME-Version: 1.0",
    "Content-Type: text/plain; charset=utf-8",
    "Content-Transfer-Encoding: base64",
    "",
    body,
  ].join("\r\n");
}
