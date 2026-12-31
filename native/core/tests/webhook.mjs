// Webhook messages (feature webhook) between three native desktop cores,
// through the whole native server (Voice Server 1.13.0 or later): what is
// posted with curl, to the address Integrations shows, over the server's
// webhook port. Run like community.mjs, in a disposable Secret Service session:
//   node native/core/tests/webhook.mjs <invid-voice> <webhook_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { makeWebhookDevice, run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node webhook.mjs <invid-voice> <webhook_probe>");

/** Reads the server's database while it is in use. */
function stored(server, work) {
  const db = new DatabaseSync(server.db, { readOnly: true });
  try { return work(db); } finally { db.close(); }
}

/** Posts Discord's JSON with curl, which trusts the server's self-signed certificate and checks its name. */
function curl(server, address, record) {
  const done = spawnSync("curl", ["--silent", "--show-error", "--max-time", "20", "--cacert", server.cert, "--write-out", "\n%{http_code}",
    "--header", "Content-Type: application/json", "--data", JSON.stringify(record), address], { encoding: "utf8" });
  assert.equal(done.status, 0, done.stderr);
  const at = done.stdout.lastIndexOf("\n");
  return { status: Number(done.stdout.slice(at + 1)), text: done.stdout.slice(0, at) };
}

/** Posts once the server has the channel's key, which the apps give it, and gives the message's id. */
async function post(server, address, record) {
  for (const end = Date.now() + 20000; ; await sleep(500)) {
    const said = curl(server, `${address}?wait=true`, record);
    if (said.status === 200) return Number(JSON.parse(said.text).id);
    assert([429, 503].includes(said.status) && Date.now() < end, `not posted: ${said.status} ${said.text}`);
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

let replaced, address;
await run({ program, probe, whole: true, permission: "text.manage", clients: [11, 12, 14], texts: ["News", "Fresh", "Plain"], steps: [
  ["Unreachable", "While the webhook port is off, a webhook that was made has no address"],
  ["Turn the port on", async server => server.set("integrationsPort", await server.freePort())],
  ["Post to News", async (server, at) => {
    address = at;
    const [news] = server.texts;
    const said = curl(server, at, { content: "**Deployed**", username: "GitHub",
      embeds: [{ title: "Build passed", color: 4631384, fields: [{ name: "Branch", value: "main", inline: true }] }] });
    assert.deepEqual(said, { status: 204, text: "" });
    assert.deepEqual(given(server), [[news, 1]]);
  }],
  ["Opened", "With two people's messages in the channel, a post made with curl was sealed by the server and verified by another member, with its name, tag and embed"],
  ["Post to Fresh", async (server, at) => {
    const [news, fresh] = server.texts;
    assert.equal(curl(server, at, { content: "first" }).status, 204);
    // Only the two channels with a webhook: not the third, which has a key.
    assert.deepEqual(given(server).sort(), [[news, 1], [fresh, 1]].sort());
  }],
  ["Started", "A channel nobody had written in got its first key when it got a webhook"],
  ["Post after deletion", async (server, at) => {
    const said = curl(server, at, { content: "late" });
    assert.equal(said.status, 401, said.text);
  }],
  ["Look at the keys of Fresh", async server => {
    const fresh = server.texts[1];
    const { sealed } = stored(server, db =>
      db.prepare("SELECT sealed FROM messages WHERE channel_id=? AND author_id=11").get(fresh));
    assert(JSON.parse(sealed).epoch > 1);
    assert.deepEqual(given(server).filter(([channel]) => channel === fresh), []);
  }],
  ["Deleted", "A deleted webhook's address is refused at once, and what is written there next has a key the server never got"],
  ["Change what is stored", async server => {
    const [news] = server.texts;
    const ids = [];
    for (const body of ["other device", "untouched", "again"]) ids.push(await post(server, address, { content: body }));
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
    assert.equal(curl(server, address, { content: "new key" }).status, 503);
  }],
  ["Changed", "Another webhook key was reported, given no text key, and the first one's posts still open"],
  ["Turn the port off", async server => server.set("integrationsPort", 0)],
] });
console.log("Native webhook checks passed");
