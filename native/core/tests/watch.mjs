// Watch together between two native desktop cores, through the native
// server (Voice Server 1.4.0). Run like text.mjs, in a disposable Secret
// Service session:
//   node native/core/tests/watch.mjs <invid-control> <watch_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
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
assert(program && probe, "usage: node watch.mjs <invid-control> <watch_probe>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-watch-"));
const issuer = makeIssuer();
const children = [];
let child;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  const lobby = store.channels().find(c => c.kind === "voice");
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    // watch.sync every 600 ms instead of 10 s (debug servers only).
    { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, INVID_TEST_WATCH_SYNC_MS: "600" } });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);

  const fixture = { port, server: serverId, channel: lobby.id, pin: new X509Certificate(pair.cert).fingerprint256,
    clients: [11, 12].map(id => ({ account: id, passes: [issuer.pass(serverId, { id, name: `probe${id}` })] })) };
  const watch = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
  children.push(watch);
  watch.stdin.end(JSON.stringify(fixture) + "\n");
  const said = createInterface({ input: watch.stdout })[Symbol.asyncIterator]();
  const word = async () => {
    const result = await Promise.race([said.next(), sleep(240000, null, { ref: false })]);
    assert(result && !result.done, "the probe said nothing");
    return result.value.trim();
  };
  assert.equal(await word(), "Started");
  console.log("A native client started Watch together; the other saw the session and its notice");
  const synced = await word();
  assert(["Synced", "Unsynced"].includes(synced), synced);
  console.log(synced === "Synced"
    ? "watch.sync reached the other client, both agreed where playback was, and a player knocked 2 s ahead was corrected (a jump, or a quarter slower where speeds are offered)"
    : "The server has no watch.sync: skipped the periodic sync check");
  assert.equal(await word(), "Followed");
  console.log("Only the person in control could add or play; pause and seek reached the viewer");
  assert.equal(await word(), "Queued");
  console.log("A queued link played after a skip, and its end left nothing current");
  assert.equal(await word(), "Handed");
  console.log("Control was handed over, came back to the earliest viewer, and the last to leave ended it");
  const stopped = await word();
  assert(["Ended", "Stopped"].includes(stopped), stopped);
  console.log(stopped === "Ended"
    ? "The person in control stopped it, and the server ended the session for everyone at once"
    : "The person in control stopped it on a server without watch.stop: nothing played, the queue emptied, and they were out");
  assert.equal(await word(), "Done");
  console.log("Native Watch together checks passed");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
