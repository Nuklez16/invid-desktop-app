// Starts the real Invid Voice Server (INVID_VOICE_SERVER_DIR, or the
// invid-voice-server checkout beside this repo) for tests/e2e_server.rs, and
// stands in for what the server cannot see: Invid.au's voice passes, device
// bundles, and the durable archive's commits and sealed records (random bytes,
// as the server never opens them). MLS, QUIC and media are the engine's own.
//
// Lines in on stdin, lines out on stdout, as JSON:
//   out {"ready":true,"serverId","port","cert","initialKey"}
//   in  {"id","op":"session","user":{"id","name"}}
//   out {"re","ticket","port","token","deviceId","bundle","seed"}
//   in  {"id","op":"commit","device","channelId","epoch","recipients"}
//   in  {"id","op":"sealed","device","epoch"}
// Closing stdin stops the server.

import { request } from "node:https";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const serverDir = resolve(process.env.INVID_VOICE_SERVER_DIR ?? join(import.meta.dirname, "..", "..", "..", "..", "..", "invid-voice-server"));
const load = (path: string) => import(pathToFileURL(join(serverDir, path)).href);
const { App } = await load("src/app.ts");
const { Store } = await load("src/store.ts");
const { silenceLogs } = await load("src/log.ts");
const { makeCommit, makeDevice, makeIssuer, makeSealed, tempDir } = await load("test/helpers.ts");

silenceLogs(true);

async function freePorts(count: number): Promise<number[]> {
  const servers = await Promise.all(Array.from({ length: count }, () => new Promise<ReturnType<typeof createServer>>((done) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => done(server));
  })));
  const ports = servers.map((server) => (server.address() as { port: number }).port);
  await Promise.all(servers.map((server) => new Promise((done) => server.close(done))));
  return ports;
}

const issuer = makeIssuer();
const dataDir = tempDir("engine-e2e");
const [clientPort, panelPort] = await freePorts(2);
const store = new Store(join(dataDir, "voice.db"));
store.setSetting("clientPort", String(clientPort));
store.setSetting("panelPort", String(panelPort));
store.setSetting("publicIp", "127.0.0.1");
const serverId: string = store.serverId;
store.close();
const app = new App({ dataDir, keysSource: issuer.keysFile });
await app.start();
const cert: string = app.certificate.cert;

/** POST over HTTPS, trusting only this server's certificate, as the app pins it. */
function post(path: string, body: object): Promise<{ status: number; body: any }> {
  return new Promise((done, fail) => {
    const req = request({
      host: "127.0.0.1", port: clientPort, path, method: "POST", ca: cert,
      checkServerIdentity: () => undefined, headers: { "Content-Type": "application/json" },
    }, (res) => {
      let text = "";
      res.on("data", (chunk) => (text += chunk));
      res.on("end", () => done({ status: res.statusCode ?? 0, body: JSON.parse(text) }));
    });
    req.on("error", fail);
    req.end(JSON.stringify(body));
  });
}

const devices = new Map<string, any>();
const out = (value: object) => process.stdout.write(JSON.stringify(value) + "\n");

async function handle(command: any): Promise<object> {
  if (command.op === "session") {
    const device = makeDevice(command.user.id);
    devices.set(device.deviceId, device);
    const session = await post("/api/session", { protocol: 2, deviceId: device.deviceId, pass: issuer.pass(serverId, command.user) });
    if (session.status !== 200) throw new Error(`session ${session.status}: ${JSON.stringify(session.body)}`);
    // The raw Ed25519 seed: the last 32 bytes of the PKCS#8 encoding.
    const der = Buffer.from(device.keys.ed25519, "base64url");
    return {
      ticket: session.body.ticket, port: session.body.port, token: session.body.token,
      deviceId: device.deviceId, bundle: device.bundle, seed: der.subarray(der.length - 32).toString("base64url"),
    };
  }
  const device = devices.get(command.device);
  if (!device) throw new Error("unknown device");
  if (command.op === "commit") return { commit: makeCommit(device, "text", command.channelId, command.epoch, command.recipients) };
  if (command.op === "sealed") return { sealed: makeSealed(device, command.epoch) };
  throw new Error("unknown op");
}

out({ ready: true, serverId, port: clientPort, cert, initialKey: app.store.peekSecret("initialPrivilegeKey") ?? "" });
const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  const command = JSON.parse(line);
  handle(command).then(
    (result) => out({ re: command.id, ...result }),
    (error) => out({ re: command.id, error: String(error?.message ?? error) }),
  );
});
lines.on("close", async () => {
  await app.stop();
  process.exit(0);
});
