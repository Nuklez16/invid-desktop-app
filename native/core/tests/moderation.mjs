// Moderation between native desktop cores (poke, mute, time-out, kick), through the native server.
// Adapted from the server repository's native/control/tests/voice.mjs; that
// checkout is only read. Run in a disposable Secret Service session:
//   INVID_TEST_PROTECTED=1 dbus-run-session -- sh -c '
//     eval $(printf pw | gnome-keyring-daemon --daemonize --login --components=secrets)
//     node native/core/tests/moderation.mjs <invid-control> <moderation_probe>'
// INVID_TEST_AFK_UNIT_MS=300 (a debug server's test "minute") also checks the
// AFK move on a server with channel.afk.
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
assert(program && probe, "usage: node moderation.mjs <invid-control> <moderation_probe>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-moderation-"));
const issuer = makeIssuer();
const children = [];
let child;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  // The first client is an Admin; the others have only what everyone has.
  for (const id of [11, 12, 13]) store.touchMember(id, `probe${id}`, null);
  store.grantRole(11, "admin", "fixture");
  const fileChannel = store.channels().find(channel => channel.kind === "voice").id;
  store.addFile({ id: "fixture-file", channelId: fileChannel, name: "fixture.txt", size: 12,
    uploader: { id: 12, username: "probe12" }, createdAt: Date.now() });
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);
  const fixture = { port, fileChannel, server: serverId, pin: new X509Certificate(pair.cert).fingerprint256,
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
    ["Reordered", "Away and mute restored, the Admin reordered channels, and stale and unauthorized moves were refused"],
    ["Afk", "The AFK channel was set and cleared (and with INVID_TEST_AFK_UNIT_MS, a quiet member was moved while an active one stayed), where the server has it"],
    ["Managed", "The Admin created and edited a category and text channel, a second member saw the updates, and unauthorized and stale writes were refused"],
    ["Administered", "Channel overrides, limits, defaults, encrypted file transfer and deletion, and channel and category deletion took effect"],
    ["Allowed", "The Admin may kick, ban and poke; a plain member only pokes"],
    ["Poked", "A sealed poke note reached its recipient with the sender's name, and a plain poke came back"],
    ["Refused", "A member without the key was refused"],
    ["Muted", "The server mute and the time-out reached their target, and member.info answered"],
    ["Kicked", "A kick ended the other session with its reason"],
    ["Logged", "The local server log recorded presence, a verified poke, a server mute and a disconnect"],
    ["Left", "Someone who closed the app showed as disconnected in the server log"],
  ]) {
    assert.equal(await word(), step);
    console.log(note);
  }
  assert.equal(await word(), "Done");
  console.log("Native moderation checks passed");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
