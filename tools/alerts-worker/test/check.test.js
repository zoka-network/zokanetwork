import { test } from "node:test";
import assert from "node:assert/strict";
import { changed, decide, LIMITS, problems } from "../src/check.js";
import { rawMessage, subject, text } from "../src/message.js";

const NOW = Date.UTC(2026, 11, 10, 12, 0);
const fresh = (height, signed, minutesAgo = 2) => ({
  height,
  checkpoint: signed === null ? null : { height: signed },
  tip_timestamp: Math.floor(NOW / 1000) - minutesAgo * 60,
});
const network = { name: "Zoka Quantic Testnet", api: "https://api.zokascan.cc", explorer: "https://zokascan.cc" };

test("a healthy network has no problems", () => {
  assert.deepEqual(problems(fresh(20_000, 19_999), 0, NOW), []);
  assert.deepEqual(problems(fresh(20_000, 20_000 - LIMITS.checkpointLagBlocks), 0, NOW), []);
});

test("an authority that stops signing is found, with Bitnex in the text", () => {
  const found = problems(fresh(20_000, 19_000), 0, NOW);
  assert.deepEqual(found.map((p) => p.key), ["checkpoint"]);
  assert.match(found[0].text, /19000.*20000/);
  assert.match(found[0].text, /Bitnex/);
  assert.deepEqual(problems(fresh(20_000, null), 0, NOW).map((p) => p.key), ["checkpoint"]);
});

test("a chain without new blocks is found", () => {
  const found = problems(fresh(20_000, 20_000, LIMITS.stalledMinutes + 5), 0, NOW);
  assert.deepEqual(found.map((p) => p.key), ["stalled"]);
});

test("the rewards service says itself when its payments stand still", () => {
  const rewards = (delayed) => ({ state: "open", height: 5_100, opens_at: 5_000, closes_at: 20_000, delayed });
  assert.deepEqual(problems(rewards(false), 0, NOW), []);
  assert.deepEqual(problems(rewards(true), 0, NOW).map((p) => p.key), ["rewards"]);
});

test("one check without answer says nothing; two in a row is a problem", () => {
  assert.equal(problems(null, 1, NOW), null);
  assert.deepEqual(problems(null, 2, NOW).map((p) => p.key), ["unreachable"]);
});

test("a mail when a problem appears, a reminder every 6 hours and one when it ends", () => {
  const lag = problems(fresh(20_000, 19_000), 0, NOW);
  const first = decide(null, lag, 0, NOW);
  assert.equal(first.mail.kind, "alert");
  assert.equal(first.state.since, NOW);

  const soon = decide(first.state, lag, 0, NOW + 10 * 60_000);
  assert.equal(soon.mail, null);
  assert.equal(changed(first.state, soon.state), false, "nothing to write to KV");

  const later = decide(soon.state, lag, 0, NOW + LIMITS.remindHours * 3_600_000);
  assert.equal(later.mail.kind, "reminder");
  assert.equal(later.state.since, NOW, "since when, kept");

  // One check without answer in the middle neither ends nor repeats it.
  const quiet = decide(later.state, problems(null, 1, NOW), 1, NOW + 7 * 3_600_000);
  assert.equal(quiet.mail, null);
  assert.deepEqual(quiet.state.keys, ["checkpoint"]);

  const done = decide(quiet.state, [], 0, NOW + 8 * 3_600_000);
  assert.equal(done.mail.kind, "resolved");
  assert.deepEqual(done.state.keys, []);
  assert.equal(decide(done.state, [], 0, NOW + 9 * 3_600_000).mail, null);
});

test("a second, different problem is mailed at once", () => {
  const lag = problems(fresh(20_000, 19_000), 0, NOW);
  const first = decide(null, lag, 0, NOW);
  const both = problems(fresh(20_000, 19_000, 60), 0, NOW);
  const next = decide(first.state, both, 0, NOW + 10 * 60_000);
  assert.equal(next.mail.kind, "alert");
  assert.deepEqual(next.state.keys, ["checkpoint", "stalled"]);
  assert.equal(next.state.since, NOW);
});

test("the mail is plain UTF-8 text the mail service accepts", () => {
  const mail = { kind: "alert", problems: problems(fresh(20_000, 19_000), 0, NOW) };
  const raw = rawMessage({
    from: "alertas@zoka.network",
    to: "zokanetwork@proton.me",
    subjectText: subject(network, mail),
    bodyText: text(network, mail, NOW),
    nowMs: NOW,
    id: "test",
  });
  assert.match(raw, /^From: Zoka alertas <alertas@zoka\.network>\r\n/);
  assert.match(raw, /\r\nSubject: \[Zoka\] Alerta en Zoka Quantic Testnet\r\n/);
  assert.match(raw, /\r\nMessage-ID: <test@zoka\.network>\r\n/);
  const body = raw.split("\r\n\r\n")[1].replace(/\r\n/g, "");
  const decoded = new TextDecoder().decode(Uint8Array.from(atob(body), (c) => c.charCodeAt(0)));
  assert.match(decoded, /La autoridad no firma/);
  assert.match(decoded, /revisión del 2026-12-10 12:00 UTC/);
  assert.match(decoded, /https:\/\/api\.zokascan\.cc\/status/);
  const accented = rawMessage({ from: "a@zoka.network", to: "b@x", subjectText: "Resolución", bodyText: "", nowMs: NOW, id: "x" });
  assert.match(accented, /Subject: =\?UTF-8\?B\?/);
});
