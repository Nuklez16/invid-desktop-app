// Short invite links end to end, against a real website: an admin's app and
// the server's web panel get one short link for one invite, its page opens in
// a browser with the right button, a member pastes it and joins without the
// server's password, and revoking the invite takes the link down. Then the
// same for a link the panel made first. Leaves nothing on the website.
// Not part of scripts/test-native-desktop.sh, as it needs the website. Build
// the probe with INVID_LINK_SITE=dev.invid.au (in a target folder of its own)
// and run in a disposable Secret Service session, like invite.mjs:
//   node native/core/tests/short_link.mjs <invid-voice> <invite_probe> [headless Chromium] [folder for pictures]
import assert from "node:assert/strict";
import { spawn, spawnSync, execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { mkdtempSync, readFileSync, rmSync, existsSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";

const [, , program, probe, browser, pictures] = process.argv;
assert(program && probe, "usage: node short_link.mjs <invid-voice> <invite_probe> [chromium] [pictures]");
const SITE = process.env.INVID_LINK_ORIGIN ?? "https://dev.invid.au";
const server = [process.env.INVID_VOICE_SERVER_DIR, resolve(import.meta.dirname, "../../../../invid-voice-server"), "/srv/invid-voice-server"]
  .find(dir => dir && existsSync(join(dir, "src/store.ts")));
const from = path => import(pathToFileURL(join(server, path)).href);
const { Store } = await from("src/store.ts");
const { makeIssuer } = await from("test/helpers.ts");

const dir = mkdtempSync(join(tmpdir(), "invid-short-link-"));
const data = join(dir, "data");
const issuer = makeIssuer();
let child, run;
async function freePort() {
  const listener = createServer().listen(0, "127.0.0.1");
  await once(listener, "listening");
  const { port } = listener.address();
  listener.close();
  return port;
}
const cli = (...args) => {
  const done = spawnSync(program, ["--data", data, ...args], { encoding: "utf8" });
  assert.equal(done.status, 0, done.stderr);
  return done.stdout.trim();
};
const status = async url => (await fetch(url)).status;
const onSite = url => `${SITE}/api/voice/invites/${url.split("/").pop()}`;
/** The page as a browser has it, and a picture of it. */
function page(url, name) {
  if (!browser) return null;
  // Its own D-Bus calls would start desktop portals in the test's session.
  const env = { ...process.env, DBUS_SESSION_BUS_ADDRESS: "disabled:" };
  const common = ["--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--window-size=1100,800"];
  if (pictures) spawnSync(browser, [...common, `--screenshot=${join(pictures, name)}`, url], { env });
  return execFileSync(browser, [...common, "--dump-dom", url], { encoding: "utf8", env, stdio: ["ignore", "pipe", "ignore"] });
}
try {
  const [port, panelPort] = [await freePort(), await freePort()];
  const password = "a fixture password";
  for (const [key, value] of Object.entries({ clientPort: port, panelPort, inviteSite: SITE, serverPassword: password })) cli("set", key, String(value));
  const code = cli("setup-code");
  const store = new Store(join(data, "voice.db"));
  store.touchMember(11, "probe11", null);
  store.grantRole(11, "admin", "fixture");
  const serverId = store.serverId;
  store.close();
  const log = [];
  child = spawn(program, ["--data", data, "--keys", issuer.keysFile], { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, INVID_VOICE_SWEEP_MS: "1000" } });
  createInterface({ input: child.stdout }).on("line", line => log.push(line));
  for (const end = Date.now() + 15000; !log.some(line => line.includes("Web panel: ")); await sleep(50)) assert(Date.now() < end, log.join("\n"));
  let cookie = "";
  const api = async (method, path, body) => {
    const response = await fetch(`http://127.0.0.1:${panelPort}/api${path}`, { method, headers: { ...(body && { "Content-Type": "application/json" }), Cookie: cookie }, body: body && JSON.stringify(body) });
    cookie = response.headers.get("set-cookie")?.split(";")[0] ?? cookie;
    const reply = await response.json();
    assert(response.ok, `${method} ${path.split("/")[1]}: ${reply.message}`);
    return reply;
  };
  await api("POST", "/setup", { code, password: "correct horse battery" });
  const pin = new X509Certificate(readFileSync(join(data, "tls/self-signed.crt"))).fingerprint256;
  const address = `127.0.0.1:${port}`;

  const short = join(dir, "short");
  const fixture = { port, server: serverId, password, pin, short,
    clients: [11, 12, 13, 14].map(id => ({ account: id, passes: Array.from({ length: 16 }).map(() => issuer.pass(serverId, { id, name: `probe${id}` })) })) };
  const own = Object.fromEntries(["DATA", "CONFIG", "CACHE"].map(kind => [`XDG_${kind}_HOME`, join(dir, kind)]));
  run = spawn(probe, [], { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, ...own } });
  const said = createInterface({ input: run.stdout })[Symbol.asyncIterator]();
  const word = async expected => {
    const result = await Promise.race([said.next(), sleep(120000, null, { ref: false })]);
    assert.equal(result?.value?.trim(), expected);
  };
  run.stdin.write(JSON.stringify(fixture) + "\n");
  await word("Made");
  await word("Shortened");
  const url = readFileSync(short, "utf8");
  assert.match(url, new RegExp(`^${SITE}/invite/[A-Za-z0-9]{8}$`));
  const [invite] = (await api("GET", "/invites")).invites;
  assert.equal((await api("POST", `/invites/${invite.token}/link`, { address })).url, url);
  console.log("The app and the panel got the same short link for one invite");
  const direct = `invid://join?a=${address}&fp=${pin.replaceAll(":", "").toLowerCase()}&t=${invite.token}`;
  const html = page(url, "invite.png");
  if (html) {
    assert(html.includes(`href="${direct.replaceAll("&", "&amp;")}"`), "the button opens the invite");
    console.log("Its page opened in a browser, and its button holds the invite's own link");
  }
  run.stdin.write("go\n");
  await word("Refused");
  await word("Joined");
  console.log("A member pasted it and joined without the server's password");
  await word("Used up");
  await word("Again");
  await word("Taken down");
  assert.equal(await status(url), 404);
  assert(!page(url, "gone.png")?.includes("invid://"));
  console.log("Revoked in the app, the link was gone from the website");
  for (const step of ["Revoked", "Saved", "Unspent", "Paused", "Left", "Done"]) await word(step);

  // Made and revoked in the panel, which holds this one's secret.
  const { invite: made } = await api("POST", "/invites", { hours: 1 });
  const { url: other } = await api("POST", `/invites/${made.token}/link`, { address });
  assert.equal(await status(other), 200);
  assert.equal((await (await fetch(onSite(other))).json()).token, made.token);
  await api("DELETE", `/invites/${made.token}`);
  for (const end = Date.now() + 15000; await status(onSite(other)) !== 404; await sleep(500)) assert(Date.now() < end, "still there");
  console.log("A link the panel made went when the panel revoked its invite");
  console.log("Short invite link checks passed");
} finally {
  for (const process of [run, child]) if (process && process.exitCode === null && process.signalCode === null) { process.kill(); await once(process, "exit"); }
  for (const path of [dir, dirname(issuer.keysFile)]) rmSync(path, { recursive: true, force: true });
}
