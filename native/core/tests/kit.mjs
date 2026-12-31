// What the checks of things done in voice share: a native server from the
// sibling checkout with two native clients, where the second has one extra
// permission through a role. Not a check itself.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { X509Certificate, sign } from "node:crypto";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { request } from "node:https";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";

const checkout = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(checkout, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer, makeDevice } = await from("test/helpers.ts");

/** The keys of a webhook device, as the server stores its own. */
export const makeWebhookDevice = () => makeDevice(2 ** 53 - 1);

const over = child => child.exitCode !== null || child.signalCode !== null;
async function end(child) {
  if (child && !over(child)) { child.kill(); await once(child, "exit"); }
}

/**
 * Someone in a voice channel whose app declares nothing, on the server at
 * `port` with `cert`; `peer` is the server's example. `ask` sends a record
 * and gives its answer, `leave` leaves the channel.
 */
export async function oldApp({ peer, id, channel, port, cert, issuer, serverId, children }) {
  const device = makeDevice(id);
  const body = { pass: issuer.pass(serverId, { id, name: `probe${id}` }), protocol: 2, deviceId: device.deviceId };
  const grant = await new Promise((done, fail) => {
    const req = request({ host: "127.0.0.1", port, path: "/api/session", method: "POST", ca: cert, agent: false,
      minVersion: "TLSv1.3", ecdhCurve: "X25519MLKEM768", headers: { "Content-Type": "application/json" },
      signal: AbortSignal.timeout(8000) }, res => {
      let text = "";
      res.on("data", chunk => { text += chunk; });
      res.on("end", () => done(JSON.parse(text)));
    }).on("error", fail);
    req.end(JSON.stringify(body));
  });
  const run = spawn(peer, [], { stdio: ["pipe", "pipe", "inherit"] });
  children.push(run);
  const lines = createInterface({ input: run.stdout })[Symbol.asyncIterator]();
  const send = record => run.stdin.write(JSON.stringify(record) + "\n");
  const next = async matches => {
    const until = AbortSignal.timeout(10000);
    for (;;) {
      const result = await Promise.race([lines.next(), once(until, "abort").then(() => null)]);
      assert(result && !result.done, "the old app said nothing");
      const record = JSON.parse(result.value);
      if (matches(record)) return record;
    }
  };
  send({ cert, port: grant.port, ticket: grant.ticket });
  const hello = await next(r => r.event === "hello");
  const proof = sign(null, Buffer.from("invid-device-proof-v2\n" + JSON.stringify([device.deviceId, hello.challenge])), device.privateKey).toString("base64url");
  send({ id: 1, op: "device.register", proof, bundle: device.bundle });
  assert.equal((await next(r => r.re === 1)).ok, true);
  let last = 1;
  const ask = async record => {
    const id = ++last;
    send({ id, ...record });
    return next(r => r.re === id);
  };
  assert.equal((await ask({ op: "channel.join", channelId: channel })).ok, true);
  return { ask, leave: async () => assert.equal((await ask({ op: "channel.leave" })).ok, true) };
}

/**
 * `clients` are who connects, by account: 11 is an Admin, 12 has the extra
 * permission, 14 has nothing. `texts` names text channels to make.
 *
 * Runs `probe` against `program` (invid-control). Its lines have to be those
 * in `steps`: `[line, note]`, or `[line, async server => {}]` for what the
 * probe asks to be done, answered when that is with what it returns, if anything. It is
 * given what follows on the line.
 */
export async function run({ program, probe, permission, steps, clients = [11, 12], texts = [] }) {
  const dir = mkdtempSync(join(tmpdir(), "invid-kit-"));
  const issuer = makeIssuer();
  const children = [];
  let child;
  try {
    const db = join(dir, "voice.db");
    const store = new Store(db);
    const serverId = store.serverId;
    for (const id of [11, 12, 14]) store.touchMember(id, `probe${id}`, null);
    store.grantRole(11, "admin", "fixture");
    const role = store.createRole({ name: "Crew", colour: null, permissions: [permission], mentionable: false, hoist: false });
    store.grantRole(12, role.id, "fixture");
    const channels = ["Lounge", "Studio"].map(name => store.createChannel({ name, kind: "voice" }).id);
    const written = texts.map(name => store.createChannel({ name, kind: "text" }).id);
    store.close();
    const pair = await makeSelfSigned(["127.0.0.1"]);
    mkdirSync(join(dir, "tls"));
    writeFileSync(join(dir, "tls/cert"), pair.cert);
    writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
    let output;
    const line = async () => {
      const result = await Promise.race([output.next(), sleep(10000, null, { ref: false })]);
      assert(result && !result.done, "the server said nothing");
      return result.value;
    };
    const serve = async env => {
      child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
        { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, INVID_STAGED_POSTS: "1", ...env } });
      output = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
      return Number((await line()).split(":")[1]);
    };
    const port = await serve({});
    const server = {
      channels,
      texts: written,
      db,
      /** Posts to a webhook, as a debug build of a server that has them takes it: what became of it. */
      async post(record) {
        child.stdin.write(JSON.stringify(record) + "\n");
        // Its log comes the same way.
        for (;;) {
          const text = await line();
          if (text.startsWith("{")) return JSON.parse(text);
        }
      },
      stop: () => end(child),
      /** Stops the server, does `work` with its database and starts it again where it was. */
      async restart(work) {
        await end(child);
        const open = new DatabaseSync(db);
        try { work(open); } finally { open.close(); }
        await serve({ INVID_STAGED_PORT: String(port) });
      },
      /** Someone in a voice channel whose app declares nothing. Gives how to make them leave. */
      async old(peer, id, channel) {
        const old = await oldApp({ peer, id, channel, port, cert: pair.cert, issuer, serverId, children });
        return old.leave;
      },
    };
    const fixture = { port, server: serverId, channels, texts: written, role: role.id, pin: new X509Certificate(pair.cert).fingerprint256,
      clients: clients.map(id => ({ account: id,
        passes: [1, 2, 3].map(() => issuer.pass(serverId, { id, name: `probe${id}` })) })) };
    const asked = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
    children.push(asked);
    const said = createInterface({ input: asked.stdout })[Symbol.asyncIterator]();
    const word = async () => {
      const result = await Promise.race([said.next(), sleep(120000, null, { ref: false })]);
      assert(result && !result.done, "the probe said nothing");
      return result.value.trim();
    };
    asked.stdin.write(JSON.stringify(fixture) + "\n");
    for (const [step, then] of steps) {
      const said = await word();
      const more = typeof then !== "string" && said.startsWith(`${step} `) ? said.slice(step.length + 1) : undefined;
      if (more === undefined) assert.equal(said, step);
      if (typeof then === "string") console.log(then);
      else asked.stdin.write(`${await then(server, more) ?? "done"}\n`);
    }
    assert.equal(await word(), "Done");
  } finally {
    for (const process of children) if (!over(process)) process.kill();
    await end(child);
    for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
  }
}
