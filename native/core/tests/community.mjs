// Community requests between native desktop cores (member list, roles, typing,
// away messages, bans, device removal, leaving), through the native server.
// Adapted from the server repository's native/control/tests/voice.mjs; that
// checkout is only read. Run in a disposable Secret Service session:
//   INVID_TEST_PROTECTED=1 dbus-run-session -- sh -c '
//     eval $(printf pw | gnome-keyring-daemon --daemonize --login --components=secrets)
//     node native/core/tests/community.mjs <invid-control> <community_probe>'
// INVID_VOICE_SERVER_DIR names the server checkout (default ../invid-voice-server
// beside this repository's checkout, else /srv/invid-voice-server).
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { request } from "node:https";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node community.mjs <invid-control> <community_probe>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-community-"));
const issuer = makeIssuer();
const children = [];
let child;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  // The first client is an Admin; the others have only what everyone has.
  // 14 signed in once and never came back: listed, not online.
  for (const id of [11, 12, 13, 14]) store.touchMember(id, `probe${id}`, null);
  store.grantRole(11, "admin", "fixture");
  const fileChannel = store.channels().find(channel => channel.kind === "voice").id;
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);
  const fixture = { port, fileChannel, server: serverId, offline: 14, pin: new X509Certificate(pair.cert).fingerprint256,
    clients: [11, 12, 13].map(id => ({ account: id, passes: [issuer.pass(serverId, { id, name: `probe${id}` })] })) };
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
    ["Listed", "Everyone the server knows was listed, the member who never connected included, with connection quality"],
    ["Roles", "A role was made, given, recoloured and deleted; the member saw each change and could not delete it"],
    ["Typing", "Typing reached the other member"],
    ["Away", "An away message reached the other member"],
    ["Security", "Security codes matched across clients, a stale code was refused and a confirmed one verified the member"],
    ["Banned", "A ban ended the session with its reason, was listed, removed the member from the list, and was lifted; the banned device was removed"],
    ["Left", "A member left the server: its session ended without reconnecting and the others forgot it"],
  ]) {
    assert.equal(await word(), step);
    console.log(note);
  }
  assert.equal(await word(), "Done");
  console.log("Native community checks passed");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
