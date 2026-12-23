// Nicknames and custom statuses between two native desktop cores, through
// the native server (Voice Server 1.7.0). Run like community.mjs, in a
// disposable Secret Service session:
//   node native/core/tests/nickname.mjs <invid-control> <nickname_probe>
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
assert(program && probe, "usage: node nickname.mjs <invid-control> <nickname_probe>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-nickname-"));
const issuer = makeIssuer();
const children = [];
let child;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  // The first client is an Admin; the second has only what everyone has.
  // 14 signed in once and never came back: listed, not online.
  for (const id of [11, 12, 14]) store.touchMember(id, `probe${id}`, null);
  store.grantRole(11, "admin", "fixture");
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);
  const fixture = { port, server: serverId, offline: 14, pin: new X509Certificate(pair.cert).fingerprint256,
    clients: [11, 12].map(id => ({ account: id,
      // The second connects three times.
      passes: [1, 2, 3].map(() => issuer.pass(serverId, { id, name: `probe${id}` })) })) };
  const run = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
  children.push(run);
  const said = createInterface({ input: run.stdout })[Symbol.asyncIterator]();
  const word = async () => {
    const result = await Promise.race([said.next(), sleep(240000, null, { ref: false })]);
    assert(result && !result.done, "the probe said nothing");
    return result.value.trim();
  };
  run.stdin.write(JSON.stringify(fixture) + "\n");
  for (const [step, note] of [
    ["Named", "A member named itself; both clients showed the nickname and kept the account name"],
    ["Status", "A custom status reached the other client without changing the member's mute"],
    ["Refused", "A member without the permission could not rename the admin"],
    ["Renamed", "The admin renamed the member and someone offline, and removed a nickname"],
    ["Again", "After connecting again the saved status was sent and the nickname was still there"],
    ["Waited", "A status set during a time-out was kept over a new connection and sent when it was lifted"],
    ["Over", "A status ended on time, here and for the other client"],
  ]) {
    assert.equal(await word(), step);
    console.log(note);
  }
  assert.equal(await word(), "Done");
  console.log("Native nickname and status checks passed");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
