// Encrypted text between native desktop cores, through the native server.
// Adapted from the server repository's native/control/tests/voice.mjs; that
// checkout is only read. Run in a disposable Secret Service session:
//   INVID_TEST_PROTECTED=1 dbus-run-session -- sh -c '
//     head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
//     node native/core/tests/text.mjs <invid-control> <peer> <text_probe>'
// INVID_VOICE_SERVER_DIR names the server checkout (default ../invid-voice-server
// beside this repository's checkout, else /srv/invid-voice-server).
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { sign, X509Certificate } from "node:crypto";
import { request } from "node:https";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { DatabaseSync } from "node:sqlite";

const [, , program, peer, probe] = process.argv;
assert(program && peer && probe, "usage: node text.mjs <invid-control> <peer> <text_probe>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer, makeDevice } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-text-"));
const issuer = makeIssuer();
const children = [];
let child;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  const notes = store.createChannel({ name: "Notes", kind: "text" });
  // A keeper may remove devices but cannot see the channel, so the server
  // never asks it for the channel's new epoch.
  store.touchMember(20, "keeper", null);
  const keepers = store.createRole({ name: "Keepers", colour: null, permissions: ["member.ban"], mentionable: false, hoist: false });
  store.grantRole(20, keepers.id, "fixture");
  store.setOverride(notes.id, keepers.id, [], ["channel.view"]);
  const archive = store.createChannel({ name: "Archive", kind: "text" });
  store.touchMember(11, "probe11", null);
  const managers = store.createRole({ name: "Managers", colour: null, permissions: ["text.manage"], mentionable: false, hoist: false });
  store.grantRole(11, managers.id, "fixture");
  store.close();
  const seed = new DatabaseSync(db);
  const insert = seed.prepare("INSERT INTO messages(channel_id,author_id,body,created_at,deleted_at) VALUES (?,20,'',1,2)");
  for (let i = 0; i < 53; i++) insert.run(archive.id);
  seed.prepare("INSERT INTO read_markers(member_id,channel_id,last_read_id) VALUES (11,?,17)").run(archive.id);
  // A custom emoji, as the panel stores one: a row and its file beside the database.
  const topkek = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==", "base64");
  seed.prepare("INSERT INTO emojis(id,name,type,size,created_at) VALUES ('emoji-topkek','topkek','image/png',?,1)").run(topkek.length);
  mkdirSync(join(dir, "files"), { recursive: true });
  writeFileSync(join(dir, "files/emoji-topkek"), topkek);
  seed.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);

  const login = body => new Promise((resolve, reject) => {
    const req = request({ host: "127.0.0.1", port, path: "/api/session", method: "POST", ca: pair.cert, agent: false,
      minVersion: "TLSv1.3", ecdhCurve: "X25519MLKEM768", headers: { "Content-Type": "application/json" },
      signal: AbortSignal.timeout(8000) }, res => {
      let text = "";
      res.on("data", chunk => { text += chunk; });
      res.on("end", () => resolve({ status: res.statusCode, ...JSON.parse(text) }));
    }).on("error", reject);
    req.end(JSON.stringify(body));
  });

  /** The keeper: a raw protocol client through the server repository's peer. */
  async function keeper() {
    const device = makeDevice(20);
    const grant = await login({ pass: issuer.pass(serverId, { id: 20, name: "keeper" }), protocol: 2, deviceId: device.deviceId });
    assert.equal(grant.status, 200, JSON.stringify(grant));
    const process = spawn(peer, [], { stdio: ["pipe", "pipe", "inherit"] });
    children.push(process);
    const lines = createInterface({ input: process.stdout })[Symbol.asyncIterator]();
    const send = record => process.stdin.write(JSON.stringify(record) + "\n");
    const next = async matches => {
      for (;;) {
        const result = await Promise.race([lines.next(), sleep(10000, null, { ref: false })]);
        assert(result && !result.done, "the keeper heard nothing");
        const record = JSON.parse(result.value);
        if (record.event === "overrides") assert.notEqual(record.channelId, notes.id);
        if (matches(record)) return record;
      }
    };
    send({ cert: pair.cert, port: grant.port, ticket: grant.ticket });
    const hello = await next(r => r.event === "hello");
    const proof = sign(null, Buffer.from("invid-device-proof-v2\n" + JSON.stringify([device.deviceId, hello.challenge])), device.privateKey).toString("base64url");
    send({ id: 1, op: "device.register", proof, bundle: device.bundle });
    assert.equal((await next(r => r.re === 1)).ok, true);
    let n = 1;
    return { ask: async record => { const id = ++n; send({ id, ...record }); return next(r => r.re === id); },
      drop: () => process.kill("SIGKILL") };
  }

  const fixture = { port, server: serverId, channel: notes.id, archive: archive.id, pin: new X509Certificate(pair.cert).fingerprint256,
    clients: [11, 12, 13].map(id => ({ account: id, passes: [issuer.pass(serverId, { id, name: `probe${id}` })] })) };
  const text = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
  children.push(text);
  const said = createInterface({ input: text.stdout })[Symbol.asyncIterator]();
  const word = async () => {
    const result = await Promise.race([said.next(), sleep(240000, null, { ref: false })]);
    assert(result && !result.done, "the probe said nothing");
    return result.value.trim();
  };
  text.stdin.write(JSON.stringify(fixture) + "\n");
  assert.equal(await word(), "Exchanged");
  console.log("Two native clients exchanged encrypted text through the live group and archive");
  assert.equal(await word(), "Shared");
  console.log("A newcomer read the history once a member shared the epoch");

  // The newcomer's device goes once its connection has closed.
  const removed = Buffer.alloc(16, 13).toString("base64url");
  const kept = await keeper();
  let reply;
  for (let tries = 0; tries < 20; tries++) {
    reply = await kept.ask({ op: "device.remove", deviceId: removed });
    if (reply.ok) break;
    await sleep(500);
  }
  assert.equal(reply.ok, true, JSON.stringify(reply));
  text.stdin.write("removed\n");
  // The keeper's connection drops without a goodbye, as a crash or a lost
  // network does: the others' server logs say they disconnected.
  const card = await word();
  assert(["Sent and removed a link preview", "Sent without a link preview"].includes(card), card);
  console.log(card === "Sent without a link preview"
    ? "On a server without link.preview, a link went without its card"
    : "A link preview went sealed with its message, its picture decrypted, history brought it back, and an edit removed it");
  assert.equal(await word(), "Drop");
  kept.drop();
  text.stdin.write("dropped\n");
  assert.equal(await word(), "Done");
  console.log("A dropped connection showed as disconnected in the server log");
  child.kill();
  await once(child, "exit");
  const check = new DatabaseSync(db, { readOnly: true });
  const threadRow = check.prepare("SELECT id FROM channels WHERE parent_id=? AND kind='thread'").get(notes.id);
  const media = check.prepare("SELECT a.name,a.type,a.size,g.body,g.edited_at FROM attachments a JOIN messages g ON a.message_id=g.id WHERE a.channel_id=?").get(threadRow.id);
  assert.equal(media.name, "attachment");
  assert.equal(media.type, "application/octet-stream");
  assert.equal(media.body, "");
  assert(media.edited_at && media.size > 16);
  const childMessage = check.prepare("SELECT body,sealed FROM messages WHERE channel_id=?").get(threadRow.id);
  const wrapped = check.prepare("SELECT device_id FROM epoch_wraps WHERE channel_id=? ORDER BY device_id").all(threadRow.id);
  assert.deepEqual(wrapped.map(r => r.device_id), [11, 12].map(n => Buffer.alloc(16, n).toString("base64url")).sort());
  assert.equal(childMessage.body, "");
  assert.equal(JSON.parse(childMessage.sealed).epoch, 1);
  const epochs = check.prepare("SELECT epoch FROM text_epochs WHERE channel_id = ? ORDER BY epoch").all(notes.id).map(r => r.epoch);
  const last = check.prepare("SELECT * FROM messages WHERE channel_id = ? ORDER BY id DESC LIMIT 1").get(notes.id);
  const tagged = check.prepare("SELECT body,mentions FROM messages WHERE channel_id=? AND author_id=12 LIMIT 1").get(notes.id);
  assert.equal(tagged.body, "");
  assert.deepEqual(JSON.parse(tagged.mentions), { users: [11], roles: [], everyone: false, here: false });
  const marker = check.prepare("SELECT last_read_id FROM read_markers WHERE channel_id=? AND member_id=11").get(archive.id);
  assert.equal(marker.last_read_id, 53);
  check.close();
  assert.deepEqual(epochs, [1, 2]);
  assert.equal(JSON.parse(last.sealed).epoch, 2);
  assert.equal(last.body, "");
  console.log(`A member answered e2ee.rekey: epochs ${epochs.join(", ")}; the last message is sealed with epoch 2`);
  console.log("Reactions named who gave them, an attachment opened and decoded in memory, and searches matched words, from:, has: and in: across channels and threads");
  console.log("Notifications named the sender and text, and followed the levels nothing, muted channel and all messages");
  console.log("Native text checks passed");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
