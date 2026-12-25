// Watch together between two native desktop cores, through the native
// server (Voice Server 1.4.0; Twitch links from 1.8.0). Run like text.mjs,
// in a disposable Secret Service session:
//   node native/core/tests/watch.mjs <invid-control> <watch_probe> <peer>
// INVID_VOICE_SERVER_DIR names the server checkout; `peer` is its example,
// for someone with an older app. With INVID_WATCH_ALL=1 it fails if the
// server is too old for any of the checks.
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
import { oldApp } from "./kit.mjs";

const [, , program, probe, peer] = process.argv;
assert(program && probe && peer, "usage: node watch.mjs <invid-control> <watch_probe> <peer>");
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
  watch.stdin.write(JSON.stringify(fixture) + "\n");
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
  // What this server is too old for, said last.
  const skipped = [];
  if (synced === "Synced") {
    console.log("watch.sync reached the other client, both agreed where playback was, and a player knocked 2 s ahead was corrected (a jump, or a quarter slower where speeds are offered)");
  } else {
    skipped.push("the periodic sync (the server has no watch.sync)");
  }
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
  const live = await word();
  assert(["Live", "NoTwitch"].includes(live), live);
  if (live === "NoTwitch") {
    skipped.push("Twitch links (the server has no watch.twitch)");
  } else {
    console.log("A Twitch channel stayed at 0 through play, pause, a seek and watch.sync, and turning whispers off kept its viewer");
    assert.equal(await word(), "Recording");
    console.log("Going offline gave way to a Twitch recording, which kept a position and could be seeked");
    // Someone whose app doesn't declare watch.twitch.
    const TWITCH = "https://www.twitch.tv/some_body";
    const refused = (reply) => {
      assert.equal(reply.error, "unsupported");
      assert.deepEqual(reply.userIds, [14]);
    };
    assert.equal(await word(), "Old app in");
    const old = await oldApp({ peer, id: 14, channel: lobby.id, port, cert: pair.cert, issuer, serverId, children });
    refused(await old.ask({ op: "watch.add", url: TWITCH }));
    watch.stdin.write("done\n");
    assert.equal(await word(), "Old app joins");
    refused(await old.ask({ op: "watch.join" }));
    watch.stdin.write("done\n");
    assert.equal(await word(), "Old app watches");
    assert.equal((await old.ask({ op: "watch.join" })).ok, true);
    watch.stdin.write("done\n");
    assert.equal(await word(), "Named");
    console.log("An app without watch.twitch couldn't add a Twitch link or join one, and while it watched, adding one named its person");
  }
  watch.stdin.end();
  assert.equal(await word(), "Done");
  console.log(skipped.length
    ? `Native Watch together checks INCOMPLETE, NOT CHECKED: ${skipped.join("; ")}`
    : "Native Watch together checks passed");
  // For a run that has to cover everything, as before a release.
  assert(!skipped.length || !process.env.INVID_WATCH_ALL, "checks were skipped");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
