// One native desktop core connected to two native servers at once
// (examples/two_servers.rs): presence and mentions on both, voice on one at
// a time, a restart of one that the other doesn't notice, and background
// Connections that end quietly when they need the person.
// Run in a disposable Secret Service session, as two_clients.mjs:
//   node native/core/tests/two_servers.mjs <invid-control> <two_servers> [idle servers] [seconds]
// Build the probe with: cargo build -p invid-core --example two_servers
// With a number of servers it checks nothing: it connects to that many and
// says what sitting there costs.
// INVID_VOICE_SERVER_DIR names the server checkout, which is only read.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";

const [, , program, probe, many, seconds] = process.argv;
assert(program && probe, "usage: node two_servers.mjs <invid-control> <two_servers> [idle servers] [seconds]");
const checkout = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(checkout, path)).href);
const { Store } = await from("src/store.ts");
const { hashPassword } = await from("src/auth.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const over = child => child.exitCode !== null || child.signalCode !== null;
async function end(child) {
  if (child && !over(child)) { const gone = once(child, "exit"); child.kill(); await gone; }
}

const root = mkdtempSync(join(tmpdir(), "invid-servers-"));
const issuer = makeIssuer();
const servers = [];
let client;

/** A server of its own: database, certificate and port. */
async function serve(name, accounts) {
  const dir = join(root, name);
  mkdirSync(join(dir, "tls"), { recursive: true });
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const id = store.serverId;
  const voice = store.createChannel({ name: "Lounge", kind: "voice" }).id;
  const text = store.createChannel({ name: "notes", kind: "text" }).id;
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  const server = { child: null, port: 0 };
  servers.push(server);
  server.start = async () => {
    server.child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
      { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, ...(server.port ? { INVID_STAGED_PORT: String(server.port) } : {}) } });
    const [line] = await once(server.child.stdout, "data", { signal: AbortSignal.timeout(10000) });
    server.port = Number(String(line).split(":")[1]);
  };
  server.restart = async change => {
    await end(server.child);
    if (change) { const store = new Store(db); change(store); store.close(); }
    await server.start();
  };
  await server.start();
  server.fixture = () => ({ port: server.port, pin: new X509Certificate(pair.cert).fingerprint256, id, voice, text,
    passes: Object.fromEntries(accounts.map(account =>
      [account, Array.from({ length: 8 }, () => issuer.pass(id, { id: account, name: `person${account}` }))])) });
  return server;
}

try {
  if (many) for (let i = 0; i < Number(many); i++) await serve(`s${i}`, [31]);
  else { await serve("first", [31, 32]); await serve("second", [31, 33]); }
  client = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
  const said = createInterface({ input: client.stdout })[Symbol.asyncIterator]();
  const word = async () => {
    const result = await Promise.race([said.next(), sleep(240000, null, { ref: false })]);
    assert(result && !result.done, "the probe said nothing");
    return result.value.trim();
  };
  client.stdin.write(JSON.stringify({ servers: servers.map(s => s.fixture()), idle: many ? Number(seconds ?? 30) : 0 }) + "\n");
  if (many) {
    console.log(await word());
    assert.equal(await word(), "Done");
  } else {
    const [first] = servers;
    const done = () => client.stdin.write("done\n");
    for (const [step, then] of [
      ["Connected", "Connected to two servers at once from one process, in voice on neither"],
      ["Seen", "Saw people join and leave voice on both without being in it"],
      ["Mentioned", "A mention arrived from each, with no channel open"],
      ["Joined", "Joined voice on the first; the second was not touched"],
      ["Restart first", () => first.restart()],
      ["Reconnected", "The first restarted and came back to voice; the second kept its connection and a mention arrived meanwhile"],
      ["Restart first", () => first.restart()],
      ["Moved", "Joining voice on the second left it on the first, which reconnected later without taking it back"],
      ["Left", "Left the first server; voice on the second went on"],
      ["Password first", () => first.restart(store => store.setSetting("serverPassword", hashPassword("a password")))],
      ["Quiet", "Background connections that need a password or trust ended with that, and asked nothing"],
    ]) {
      assert.equal(await word(), step);
      if (typeof then === "string") console.log(then);
      else { await then(); done(); }
    }
    assert.equal(await word(), "Done");
    console.log("Two-server checks passed");
  }
} finally {
  if (client && !over(client)) client.kill();
  for (const server of servers) await end(server.child);
  for (const path of [root, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
