// Connection edge cases from the services sweep, on a real voice server set
// up as in voice.spec.ts: cancelling a slow connect, and a dropped connection
// that comes back still muted and with the text sent while it was gone.
// Skipped when ../invid-voice-server (or INVID_VOICE_SERVER_DIR) with its
// livekit-server binary is not there.

import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, type Browser, type Page } from "@playwright/test";

const serverDir = resolve(process.env.INVID_VOICE_SERVER_DIR ?? join(import.meta.dirname, "..", "..", "..", "invid-voice-server"));
const available = existsSync(join(serverDir, "src", "main.ts")) && existsSync(join(serverDir, "bin", "livekit-server"));

const ana = { id: 11, username: "ana" };
const ben = { id: 12, username: "ben" };

const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const jwk = publicKey.export({ format: "jwk" });
const kid = createHash("sha256").update(Buffer.from(jwk.x!, "base64url")).digest("hex").slice(0, 16);

function voicePass(serverId: string, user: typeof ana): string {
  const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const head = part({ alg: "EdDSA", typ: "JWT", kid });
  const body = part({ iss: "https://invid.au", aud: serverId, sub: String(user.id), name: user.username, avatar: null, iat: now, exp: now + 60, jti: randomUUID() });
  return `${head}.${body}.${sign(null, Buffer.from(`${head}.${body}`), privateKey).toString("base64url")}`;
}

async function freePorts(count: number): Promise<number[]> {
  const servers = await Promise.all(Array.from({ length: count }, () => new Promise<ReturnType<typeof createServer>>((done) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => done(server));
  })));
  const ports = servers.map((server) => (server.address() as { port: number }).port);
  await Promise.all(servers.map((server) => new Promise((done) => server.close(done))));
  return ports;
}

/** The button that switches to voice mode (its name is changing from "Connections" to "Voice"). */
const VOICE_MODE = /^(Connections|Voice)$/;

let daemon: ChildProcess | undefined;
let dataDir = "";
let address = "";

test.skip(!available, `No voice server with livekit-server at ${serverDir}`);
test.describe.configure({ mode: "serial" });
test.use({
  viewport: { width: 1280, height: 800 },
  ignoreHTTPSErrors: true,
  launchOptions: {
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"],
  },
});

test.beforeAll(async () => {
  dataDir = mkdtempSync(join(tmpdir(), "invid-voice-sweep-e2e-"));
  const keys = join(dataDir, "keys.json");
  writeFileSync(keys, JSON.stringify({ keys: [{ kty: "OKP", crv: "Ed25519", x: jwk.x, kid }] }));
  const [clientPort, panelPort, livekitPort, rtcTcp, rtcUdp] = await freePorts(5);
  const cli = (...args: string[]) => {
    const run = spawnSync(process.execPath, ["src/main.ts", "--data", dataDir, ...args], { cwd: serverDir, encoding: "utf8" });
    if (run.status !== 0) throw new Error(`voice server ${args.join(" ")}: ${run.stderr || run.stdout}`);
    return run.stdout.trim();
  };
  cli("set", "clientPort", String(clientPort));
  cli("set", "panelPort", String(panelPort));
  cli("set", "rtcTcpPort", String(rtcTcp));
  cli("set", "rtcUdpPort", String(rtcUdp));
  cli("set", "publicIp", "127.0.0.1");
  cli("set", "serverName", "Sweep Server");
  address = `127.0.0.1:${clientPort}`;

  daemon = spawn(process.execPath, ["src/main.ts", "--data", dataDir, "--keys", keys, "--livekit-port", String(livekitPort)], { cwd: serverDir });
  let output = "";
  await new Promise<void>((done, fail) => {
    const timer = setTimeout(() => fail(new Error(`The voice server did not start:\n${output}`)), 30_000);
    const read = (chunk: Buffer) => {
      output += chunk;
      if (output.includes("Voice service running")) {
        clearTimeout(timer);
        done();
      }
    };
    daemon!.stdout!.on("data", read);
    daemon!.stderr!.on("data", read);
    daemon!.once("exit", () => fail(new Error(`The voice server stopped:\n${output}`)));
  });
});

test.afterAll(async () => {
  if (daemon && daemon.exitCode === null) {
    daemon.removeAllListeners("exit");
    const gone = new Promise((done) => daemon!.once("exit", done));
    daemon.kill("SIGTERM");
    await gone;
  }
  if (dataDir) rmSync(dataDir, { recursive: true, force: true });
});

/** The app signed in as `user`, on a mocked Invid.au. Its WebSockets are kept on `window.sockets` so a test can drop one. */
async function openApp(browser: Browser, user: typeof ana): Promise<Page> {
  const context = await browser.newContext();
  const page = await context.newPage();
  await page.addInitScript((account) => {
    localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: account }));
    if (!localStorage.getItem("invid.voice.prefs")) {
      localStorage.setItem("invid.voice.prefs", JSON.stringify({ noiseSuppression: false, autoGainControl: false }));
    }
    const Native = window.WebSocket;
    const sockets: WebSocket[] = [];
    (window as unknown as { sockets: WebSocket[] }).sockets = sockets;
    window.WebSocket = class extends Native {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        sockets.push(this);
      }
    } as typeof WebSocket;
  }, user);
  await page.route("**/uploads/avatars/**", (route) => route.fulfill({ status: 404 }));
  await page.route("**/mobile/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace("/mobile", "");
    const json = (body: object) => route.fulfill({ json: body });
    if (path === "/auth/refresh") return json({ accessToken: "access", refreshToken: "refresh-2" });
    if (path === "/voice/pass") {
      const { serverId } = request.postDataJSON() as { serverId: string };
      return json({ success: true, pass: voicePass(serverId, user), expiresIn: 60 });
    }
    if (path === "/unread-summary") return json({ notificationsUnread: 0, messagesUnread: 0, total: 0 });
    if (path === "/messages/conversations") return json({ conversations: [], hasMore: false });
    if (path.endsWith("/friends")) return json({ success: true, friends: [] });
    if (path === "/friends/pending") return json({ success: true, pendingRequests: [] });
    if (path === "/notifications") return json({ items: [] });
    return json({ success: true });
  });
  await page.goto("/");
  await expect(page.getByRole("button", { name: VOICE_MODE })).toBeVisible();
  return page;
}

async function startConnect(page: Page) {
  await page.getByRole("button", { name: VOICE_MODE }).click();
  await page.getByRole("button", { name: "Connect to a server", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  return dialog;
}

async function connect(page: Page) {
  await startConnect(page);
  await expect(page.getByRole("region", { name: "Sweep Server" })).toBeVisible();
}

test("cancelling a slow connect stops it: the app does not connect anyway once the server answers", async ({ browser }) => {
  test.setTimeout(60_000);
  const page = await openApp(browser, ana);
  // The server's info is held back, as a slow or distant server would be.
  let release!: () => void;
  const held = new Promise<void>((done) => { release = done; });
  await page.route("**/api/info", async (route) => {
    await held;
    await route.continue();
  });
  const dialog = await startConnect(page);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText(/Connecting to/)).toBeVisible();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByText(/Connecting to/)).toBeHidden();

  release();
  await page.waitForTimeout(3_000);
  await expect(page.getByRole("region", { name: "Sweep Server" })).toBeHidden();
  await expect(page.getByText(/Connecting to|Awaiting connect retry|Reconnecting… attempt/)).toBeHidden();
  // The cancelled connect saved nothing, and a new connect works as usual.
  expect(JSON.parse(await page.evaluate(() => localStorage.getItem("invid.voice.servers") || "[]"))).toEqual([]);
  await page.unroute("**/api/info");
  await page.getByRole("region", { name: address }).getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByRole("region", { name: "Sweep Server" })).toBeVisible();
  await page.context().close();
});

test("a dropped connection comes back still muted, with the text sent while it was gone", async ({ browser }) => {
  test.setTimeout(90_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);
  await connect(anaPage);
  await connect(benPage);
  await anaPage.getByRole("button", { name: /^Lobby/ }).first().click();
  await benPage.getByRole("button", { name: /^Lobby/ }).first().click();
  const benBox = benPage.getByRole("textbox", { name: "Message Lobby" });
  await benBox.fill("before the drop");
  await benBox.press("Enter");
  await expect(anaPage.locator(".line").filter({ hasText: "before the drop" })).toBeVisible();

  // Mute is off in the remembered settings; Ana mutes in this session only.
  await anaPage.evaluate(() => {
    const prefs = JSON.parse(localStorage.getItem("invid.voice.prefs") || "{}");
    localStorage.setItem("invid.voice.prefs", JSON.stringify({ ...prefs, rememberMute: false }));
  });
  await anaPage.getByRole("button", { name: "Mute microphone" }).click();
  await expect(anaPage.getByRole("button", { name: "Unmute microphone" })).toHaveAttribute("aria-pressed", "true");

  // Ana's connection drops, and the server can't be reached for a while.
  await anaPage.route("**/api/info", (route) => route.abort());
  await anaPage.evaluate(() => {
    for (const socket of (window as unknown as { sockets: WebSocket[] }).sockets) if (socket.url.includes("/api/ws")) socket.close();
  });
  const pane = anaPage.getByRole("region", { name: "Server disconnected" });
  await expect(pane).toBeVisible();
  await expect(pane.getByRole("status")).toHaveText(/Awaiting connect retry \d+ of 15|Reconnecting… attempt \d+ of 15/);

  await benBox.fill("sent while you were gone");
  await benBox.press("Enter");
  await expect(benPage.locator(".line").filter({ hasText: "sent while you were gone" })).toBeVisible();
  await anaPage.unroute("**/api/info");

  // Back, still muted, and the message missed is there.
  await expect(anaPage.getByRole("region", { name: "Sweep Server" })).toBeVisible({ timeout: 30_000 });
  await expect(anaPage.getByRole("button", { name: "Unmute microphone" })).toHaveAttribute("aria-pressed", "true");
  await expect(anaPage.locator(".line").filter({ hasText: "sent while you were gone" })).toBeVisible({ timeout: 15_000 });
  await expect(anaPage.locator(".line").filter({ hasText: "before the drop" })).toHaveCount(1);
  await anaPage.context().close();
  await benPage.context().close();
});
