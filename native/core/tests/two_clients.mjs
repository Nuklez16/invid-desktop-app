// Two native desktop cores through the native server, as two people use
// it: connect, join one voice channel, talk in a text channel, mute, come
// back by themselves after the server restarts, and go back to the channel
// when launched again (examples/two_clients.rs).
// Adapted from share.mjs and the server repository's voice.mjs; the server
// checkout is only read. Run in a disposable Secret Service session:
//   INVID_TEST_PROTECTED=1 dbus-run-session -- sh -c '
//     head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
//     node native/core/tests/two_clients.mjs <invid-control> <two_clients>'
// Build the probe with: cargo build -p invid-core --example two_clients
// INVID_VOICE_SERVER_DIR names the server checkout (default ../invid-voice-server
// beside this repository's checkout, else /srv/invid-voice-server).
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

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node two_clients.mjs <invid-control> <two_clients>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-two-"));
const issuer = makeIssuer();
let child;
let clients;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  const lounge = store.createChannel({ name: "Lounge", kind: "voice" });
  const notes = store.createChannel({ name: "notes", kind: "text" });
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });

  /** Starts the server, on `fixed` when restarting it where it was. */
  async function start(fixed) {
    child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
      { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, ...(fixed ? { INVID_STAGED_PORT: String(fixed) } : {}) } });
    const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
    return Number(String(line).split(":")[1]);
  }
  const port = await start();

  // A fresh pass for each sign-in: the first, and each reconnect.
  const passes = id => Array.from({ length: 6 }, () => issuer.pass(serverId, { id, name: `person${id}` }));
  const fixture = { port, server: serverId, voice: lounge.id, text: notes.id,
    pin: new X509Certificate(pair.cert).fingerprint256,
    // The third is the first person's other device.
    clients: [...[31, 32].map(id => ({ account: id, passes: passes(id) })), { account: 31, device: 41, passes: passes(31) }] };
  clients = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
  const said = createInterface({ input: clients.stdout })[Symbol.asyncIterator]();
  const word = async () => {
    const result = await Promise.race([said.next(), sleep(180000, null, { ref: false })]);
    assert(result && !result.done, "the probe said nothing");
    return result.value.trim();
  };
  clients.stdin.write(JSON.stringify(fixture) + "\n");
  assert.equal(await word(), "Joined");
  console.log("Both clients connected and joined the voice channel with a confirmed group");
  assert.equal(await word(), "Talked");
  console.log("They exchanged encrypted, verified text both ways");
  assert.equal(await word(), "Muted");
  console.log("One muted and the other saw it");
  assert.equal(await word(), "Restart");
  const gone = once(child, "exit");
  child.kill();
  await gone;
  await start(port);
  clients.stdin.write("restarted\n");
  assert.equal(await word(), "Reconnected");
  console.log("After the server restarted both came back to the channel by themselves, still muted");
  assert.equal(await word(), "Back");
  console.log("One quit and launched again, and was back in the channel");
  assert.equal(await word(), "Kept");
  console.log("Its Server log still had the lines from before, apart from the new connection's; the other kept none");
  assert.equal(await word(), "Replaced");
  console.log("Launched while its old connection lingered, it was back in the channel too");
  assert.equal(await word(), "Elsewhere");
  console.log("Their other device launched and left voice with the first");
  assert.equal(await word(), "Moved");
  console.log("Voice moved to it still muted, and each device showed the same mute");
  assert.equal(await word(), "Done");
  console.log("The conversation went on with its history");
  console.log("Two-client checks passed");
} finally {
  if (clients && clients.exitCode === null && clients.signalCode === null) clients.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
