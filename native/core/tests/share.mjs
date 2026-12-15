// Screen sharing between native desktop cores, through the native server:
// one shares the engine's test pattern, the other watches it decrypted and
// decoded (examples/share_probe.rs). Adapted from text.mjs; the server
// checkout is only read. Run in a disposable Secret Service session:
//   INVID_TEST_PROTECTED=1 INVID_OPENH264=<Cisco's libopenh264-2.7.0> dbus-run-session -- sh -c '
//     head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
//     node native/core/tests/share.mjs <invid-control> <share_probe>'
// Build the probe with: cargo build -p invid-core --features test-source --example share_probe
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
assert(program && probe, "usage: node share.mjs <invid-control> <share_probe>");
assert(process.env.INVID_OPENH264, "INVID_OPENH264 names Cisco's OpenH264 2.7.0");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-share-"));
const issuer = makeIssuer();
let child;
let sharing;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  const stage = store.createChannel({ name: "Stage", kind: "voice" });
  const quiet = store.createChannel({ name: "Quiet", kind: "voice", screenshare: false });
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);

  const fixture = { port, server: serverId, channel: stage.id, quiet: quiet.id,
    pin: new X509Certificate(pair.cert).fingerprint256,
    clients: [21, 22].map(id => ({ account: id, passes: [issuer.pass(serverId, { id, name: `share${id}` })] })) };
  sharing = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"] });
  const said = createInterface({ input: sharing.stdout })[Symbol.asyncIterator]();
  sharing.stdin.write(JSON.stringify(fixture) + "\n");
  const result = await Promise.race([said.next(), sleep(180000, null, { ref: false })]);
  assert(result && !result.done, "the probe said nothing");
  const words = result.value.trim();
  assert.match(words, /^Shared /, words);
  console.log(`A share reached the other native client decrypted and decoded: ${words.slice(7)}`);
  console.log("Stopping ended it for the watcher; a channel without screen sharing refused it before capture");
  console.log("Native share checks passed");
} finally {
  if (sharing && sharing.exitCode === null && sharing.signalCode === null) sharing.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
