// Invite links between native desktop cores, through the native server
// (Voice Server 1.7.0) with a password. Run like community.mjs, in a
// disposable Secret Service session:
//   node native/core/tests/invite.mjs <invid-control> <invite_probe>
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
assert(program && probe, "usage: node invite.mjs <invid-control> <invite_probe>");
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { hashPassword } = await from("src/auth.ts");
const { makeSelfSigned } = await from("src/tls.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-invite-"));
const issuer = makeIssuer();
const children = [];
let child;
try {
  const db = join(dir, "voice.db");
  const store = new Store(db);
  const serverId = store.serverId;
  // Only the Admin has been here before; the others come by the link.
  store.touchMember(11, "probe11", null);
  store.grantRole(11, "admin", "fixture");
  const password = "a fixture password";
  store.setSetting("serverPassword", hashPassword(password));
  store.close();
  const pair = await makeSelfSigned(["127.0.0.1"]);
  mkdirSync(join(dir, "tls"));
  writeFileSync(join(dir, "tls/cert"), pair.cert);
  writeFileSync(join(dir, "tls/key"), pair.key, { mode: 0o600 });
  child = spawn(program, ["serve-staged-admission", db, join(dir, "tls/cert"), join(dir, "tls/key"), issuer.keysFile],
    { stdio: ["ignore", "pipe", "inherit"] });
  const [line] = await once(child.stdout, "data", { signal: AbortSignal.timeout(10000) });
  const port = Number(String(line).split(":")[1]);
  const fixture = { port, server: serverId, password, pin: new X509Certificate(pair.cert).fingerprint256,
    clients: [11, 12, 13, 14].map(id => ({ account: id,
      // One for each sign-in, with some to spare for refused ones.
      passes: Array.from({ length: 20 }).map(() => issuer.pass(serverId, { id, name: `probe${id}` })) })) };
  // Folders of its own, where the probe installs the application afresh.
  const own = Object.fromEntries(["DATA", "CONFIG", "CACHE"].map(kind => [`XDG_${kind}_HOME`, join(dir, kind)]));
  const run = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, ...own } });
  children.push(run);
  const said = createInterface({ input: run.stdout })[Symbol.asyncIterator]();
  const word = async () => {
    const result = await Promise.race([said.next(), sleep(240000, null, { ref: false })]);
    assert(result && !result.done, "the probe said nothing");
    return result.value.trim();
  };
  run.stdin.write(JSON.stringify(fixture) + "\n");
  for (const [step, note] of [
    ["Made", "An admin made an invite for one use, and its link was read back"],
    ["Refused", "A link naming another certificate was refused and saved nothing"],
    ["Joined", "A member joined by the link without the server password"],
    ["Used up", "The link was over for the next person"],
    ["Again", "The member connected again with the invite kept"],
    ["Revoked", "After it was revoked the member was asked for the password, kept the bookmark, and the password let them in"],
    ["Saved", "With the server saved, a dead link stopped nobody it lets in and a live one stood in for the password"],
    ["Unspent", "A link a member didn't need to get in led to its channel and spent no use"],
    ["Paused", "An invite that was only paused was kept, not sent again by itself, and led to its channel once opened again"],
    ["Left", "After its maker left, a link still let someone new in"],
  ]) {
    assert.equal(await word(), step);
    console.log(note);
  }
  assert.equal(await word(), "Done");
  console.log("Native invite link checks passed");
} finally {
  for (const process of children) if (process.exitCode === null && process.signalCode === null) process.kill();
  if (child && child.exitCode === null && child.signalCode === null) { child.kill(); await once(child, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
