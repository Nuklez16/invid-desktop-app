// Webhook messages (feature webhook) between three native desktop cores,
// through the native server (Voice Server 1.13.0 or later). Run like
// community.mjs, in a disposable Secret Service session, with a debug build
// of the server, which takes posts on its standard input:
//   node native/core/tests/webhook.mjs <invid-control> <webhook_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { makeWebhookDevice, run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node webhook.mjs <invid-control> <webhook_probe>");

/** Reads the server's database while it is in use. */
function stored(server, work) {
  const db = new DatabaseSync(server.db, { readOnly: true });
  try { return work(db); } finally { db.close(); }
}
const hook = (server, channel) => stored(server, db =>
  db.prepare("SELECT id FROM webhooks WHERE channel_id=?").get(channel))?.id;

/** Each webhook's token by its channel, as the probe was told it. */
const tokens = new Map();

/** Posts once the server has the channel's key, which the apps give it. */
async function post(server, channel, record) {
  for (const end = Date.now() + 20000; ; await sleep(200)) {
    const webhookId = hook(server, channel);
    const said = webhookId ? await server.post({ webhookId, token: tokens.get(channel), ...record }) : { refused: "NoKey" };
    if (said.message) return said.message.id;
    assert(said.refused === "NoKey" && Date.now() < end, `not posted: ${JSON.stringify(said)}`);
  }
}

/** The keys the webhook device was given, as channel and epoch. */
function given(server) {
  return stored(server, db => {
    const people = new Set(db.prepare("SELECT device_id FROM devices").all().map(d => d.device_id));
    return db.prepare("SELECT channel_id,epoch,device_id FROM epoch_wraps").all()
      .filter(w => !people.has(w.device_id)).map(w => [w.channel_id, w.epoch]);
  });
}

let replaced;
await run({ program, probe, permission: "text.manage", clients: [11, 12, 14], texts: ["News", "Fresh", "Plain"], steps: [
  ["Post to News", async (server, token) => {
    const [news] = server.texts;
    tokens.set(news, token);
    await post(server, news, { body: "**Deployed**", name: "GitHub",
      embeds: [{ title: "Build passed", color: 4631384, fields: [{ name: "Branch", value: "main", inline: true }] }] });
    assert.deepEqual(given(server), [[news, 1]]);
  }],
  ["Opened", "A post was sealed by the server and verified by another member, with its name and embed"],
  ["Post to Fresh", async (server, token) => {
    const [news, fresh] = server.texts;
    tokens.set(fresh, token);
    await post(server, fresh, { body: "first" });
    // Only the two channels with a webhook: not the third, which has a key.
    assert.deepEqual(given(server).sort(), [[news, 1], [fresh, 1]].sort());
  }],
  ["Started", "A channel nobody had written in got its first key when it got a webhook"],
  ["Delete the webhook of Fresh", async server => hook(server, server.texts[1])],
  ["Look at the keys of Fresh", async server => {
    const fresh = server.texts[1];
    const { sealed } = stored(server, db =>
      db.prepare("SELECT sealed FROM messages WHERE channel_id=? AND author_id=11").get(fresh));
    assert(JSON.parse(sealed).epoch > 1);
    assert.deepEqual(given(server).filter(([channel]) => channel === fresh), []);
  }],
  ["Change what is stored", async server => {
    const [news] = server.texts;
    const ids = [];
    for (const body of ["other device", "untouched", "again"]) ids.push(await post(server, news, { body }));
    await server.restart(db => {
      const read = id => JSON.parse(db.prepare("SELECT sealed FROM messages WHERE id=?").get(id).sealed);
      const write = (id, sealed) => assert.equal(
        db.prepare("UPDATE messages SET sealed=? WHERE id=?").run(JSON.stringify(sealed), id).changes, 1);
      const [device, untouched, again] = ids;
      const first = db.prepare("SELECT min(id) AS id FROM messages WHERE channel_id=? AND author_id>=?").get(news, 2 ** 52).id;
      const changed = read(first);
      changed.ct = (changed.ct[0] === "A" ? "B" : "A") + changed.ct.slice(1);
      write(first, changed);
      const person = db.prepare("SELECT device_id FROM devices WHERE user_id=11").get().device_id;
      write(device, { ...read(device), device: person });
      // The same post under a second number: only the first keeps it.
      write(again, read(untouched));
    });
  }],
  ["Refused", "What people wrote after a webhook was gone was sealed with a key the server never had; changed text, another device's name and a repeated post were refused"],
  ["Replace the webhook key", async server => {
    const { deviceId, keys } = makeWebhookDevice();
    await server.restart(db => assert.equal(
      db.prepare("UPDATE settings SET value=? WHERE key='secret.webhookDevice'").run(JSON.stringify(keys)).changes, 1));
    replaced = deviceId;
  }],
  ["Look at the new key", async server => {
    // Asked for, and given by nobody.
    await sleep(6000);
    const all = stored(server, db => db.prepare("SELECT count(*) AS n FROM epoch_wraps WHERE device_id=?").get(replaced));
    assert.equal(all.n, 0);
    assert.deepEqual(await server.post({ webhookId: hook(server, server.texts[0]), token: tokens.get(server.texts[0]), body: "new key" }), { refused: "NoKey" });
  }],
  ["Changed", "Another webhook key was reported, given no text key, and the first one's posts still open"],
] });
console.log("Native webhook checks passed");
