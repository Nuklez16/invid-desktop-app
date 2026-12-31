// Webhook messages (feature webhook) between three native desktop cores,
// through the whole native server (Voice Server 1.13.0 or later): what is
// posted with curl, to the address Integrations shows, over the server's
// webhook port, and the pictures it names, which the server fetches from a host
// here (only a debug build can). Run like community.mjs, in a disposable Secret
// Service session:
//   node native/core/tests/webhook.mjs <invid-voice> <webhook_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { crc32, deflateSync } from "node:zlib";
import { makeWebhookDevice, run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node webhook.mjs <invid-voice> <webhook_probe>");

/** Reads the server's database while it is in use. */
function stored(server, work) {
  const db = new DatabaseSync(server.db, { readOnly: true });
  try { return work(db); } finally { db.close(); }
}

/** Posts Discord's JSON with curl, which trusts the server's self-signed certificate and checks its name. */
async function curl(server, address, record) {
  assert.equal(new URL(address).hostname, "127.0.0.1", "only the server here is posted to");
  // Not in this process's way: the server may ask the host here meanwhile.
  const { stdout } = await promisify(execFile)("curl", ["--silent", "--show-error", "--max-time", "20", "--cacert", server.cert, "--write-out", "\n%{http_code}",
    "--header", "Content-Type: application/json", "--data", JSON.stringify(record), address], { encoding: "utf8" });
  const at = stdout.lastIndexOf("\n");
  return { status: Number(stdout.slice(at + 1)), text: stdout.slice(0, at) };
}

/** Posts once the server has the channel's key, which the apps give it, and gives the message's id. */
async function post(server, address, record) {
  for (const end = Date.now() + 20000; ; await sleep(500)) {
    const said = await curl(server, `${address}?wait=true`, record);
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

/** A PNG with noise in it, so that its size says something. */
function png(width, height) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const [size, check] = [Buffer.alloc(4), Buffer.alloc(4)];
    size.writeUInt32BE(data.length);
    check.writeUInt32BE(crc32(body));
    return Buffer.concat([size, body, check]);
  };
  const header = Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 8, 2, 0, 0, 0]);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  const rows = Buffer.alloc((width * 3 + 1) * height, (_ => {
    const line = Buffer.alloc(width * 3 + 1);
    for (let x = 1; x < line.length; x++) line[x] = (x * 37) % 251;
    return line;
  })());
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", header), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))]);
}

const gif = Buffer.from("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7", "base64");
/** What the picture host has. The last starts like a PNG and isn't one. */
const pictures = { "/avatar.png": png(64, 64), "/graph.gif": gif, "/broken.png": Buffer.concat([png(9, 9).subarray(0, 40), Buffer.alloc(500, 7)]) };
const asked = [];
const host = createServer((req, res) => {
  asked.push(req.url);
  if (req.url === "/moved.png") return res.writeHead(302, { Location: "/avatar.png" }).end();
  res.writeHead(pictures[req.url] ? 200 : 404).end(pictures[req.url]);
}).listen(0, "127.0.0.1");
await once(host, "listening");
const pictureHost = `127.0.0.1:${host.address().port}`;

let replaced, address;
await run({ program, probe, whole: true, env: { INVID_TEST_PICTURE_HOST: pictureHost }, permission: "text.manage", clients: [11, 12, 14], texts: ["News", "Fresh", "Plain"], steps: [
  ["Unreachable", "While the webhook port is off, a webhook that was made has no address"],
  ["Turn the port on", async server => server.set("integrationsPort", await server.freePort())],
  ["Post to News", async (server, at) => {
    address = at;
    const [news] = server.texts;
    const said = await curl(server, at, { content: "**Deployed**", username: "GitHub",
      embeds: [{ title: "Build passed", color: 4631384, fields: [{ name: "Branch", value: "main", inline: true }] }] });
    assert.deepEqual(said, { status: 204, text: "" });
    assert.deepEqual(given(server), [[news, 1]]);
  }],
  ["Opened", "With two people's messages in the channel, a post made with curl was sealed by the server and verified by another member, with its name, tag and embed"],
  // Without a public address of its own it fetches nothing. This is a name server's, which it never asks.
  ["Give the server an address", async server => server.set("publicIp", "198.41.0.4")],
  ["Post pictures", async server => {
    const from = path => `http://${pictureHost}${path}`;
    await post(server, address, { content: "pictures", avatar_url: from("/avatar.png"), embeds: [
      { title: "whole", image: { url: from("/graph.gif") }, thumbnail: { url: from("/moved.png") } },
      { title: "damaged", image: { url: from("/broken.png") } },
    ] });
    assert.deepEqual(asked.sort(), ["/avatar.png", "/broken.png", "/graph.gif", "/moved.png"]);
    return ["/avatar.png", "/graph.gif"].map(path => pictures[path].toString("base64url")).join(" ");
  }],
  ["Pictured", "The pictures a post named were fetched by the server and opened by another member as the same bytes, each fit to show; a damaged one is refused and one that redirects isn't there"],
  // It is what Integrations would show from now on. The server refuses changes
  // from apps until it has read what its command line changed.
  ["Take the address away", async server => {
    server.set("publicIp", "");
    await sleep(2000);
  }],
  ["Post to Fresh", async (server, at) => {
    const [news, fresh] = server.texts;
    assert.equal((await curl(server, at, { content: "first" })).status, 204);
    // Only the two channels with a webhook: not the third, which has a key.
    assert.deepEqual(given(server).sort(), [[news, 1], [fresh, 1]].sort());
  }],
  ["Started", "A channel nobody had written in got its first key when it got a webhook"],
  ["Post after deletion", async (server, at) => {
    const said = await curl(server, at, { content: "late" });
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
    assert.equal((await curl(server, address, { content: "new key" })).status, 503);
  }],
  ["Changed", "Another webhook key was reported, given no text key, and the first one's posts still open"],
  ["Turn the port off", async server => server.set("integrationsPort", 0)],
] });
host.close();
host.closeAllConnections();
console.log("Native webhook checks passed");
