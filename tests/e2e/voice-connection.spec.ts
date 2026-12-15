import { attachEngine } from "./previewEngine";
// What happens to the app when its voice server goes away and comes back,
// on a real voice server: the window keeps responding (no stalls, no retry
// storm, no errors), reconnecting runs on its backoff, and the connection
// comes back by itself once the server is up again. The server runs in its
// own process group here so a test can stop it, kill it outright with its
// the native relay, and start it again on the same ports and data.
// Skipped when ../invid-voice-server (or INVID_VOICE_SERVER_DIR) with its
// invid-relay binary is not there.

import { createSocket } from "node:dgram";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { connect as connectTcp, createServer as createNetServer, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, request as httpClient, test, type APIRequestContext, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { freePorts, serverDir, voiceServerAvailable } from "./voiceServer";

interface User {
  id: number;
  username: string;
}

// Each test has its own people: a new browser profile is a new device, and a
// new device of someone already on the server waits for keys to old text.
let nextId = 21;
const newUser = (username: string): User => ({ id: nextId++, username });
const SERVER = "Outage Server";
/** What the main area says while the connection to the server is being won back. */
const RECONNECTING = /Awaiting connect retry|Reconnecting… attempt|is restarting/;

const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const jwk = publicKey.export({ format: "jwk" });
const kid = createHash("sha256").update(Buffer.from(jwk.x!, "base64url")).digest("hex").slice(0, 16);

function voicePass(serverId: string, user: User): string {
  const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const head = part({ alg: "EdDSA", typ: "JWT", kid });
  const body = part({ iss: "https://invid.au", aud: serverId, sub: String(user.id), name: user.username, avatar: null, iat: now, exp: now + 60, jti: randomUUID() });
  return `${head}.${body}.${sign(null, Buffer.from(`${head}.${body}`), privateKey).toString("base64url")}`;
}

let daemon: ChildProcess | undefined;
let dataDir = "";
let keysFile = "";
let address = "";
let panel = "";
let setupCode = "";

/** Starts the server (again) on the ports and data already set up. */
async function startServer(): Promise<void> {
  const started = spawn(process.execPath, ["src/main.ts", "--data", dataDir, "--keys", keysFile], { cwd: serverDir, detached: true });
  daemon = started;
  let output = "";
  await new Promise<void>((done, fail) => {
    const timer = setTimeout(() => fail(new Error("The voice server did not start")), 30_000);
    const read = (chunk: Buffer) => {
      if (output.includes("Apps connect on port")) return;
      output = (output + chunk).slice(-8192);
      if (output.includes("Apps connect on port")) {
        clearTimeout(timer);
        done();
      }
    };
    started.stdout!.on("data", read);
    started.stderr!.on("data", read);
    started.once("exit", () => fail(new Error("The voice server stopped during startup")));
  });
}

/** Stops the server: SIGTERM lets it say it is closing; SIGKILL takes it and its native relay down at once, as a crash would. */
async function stopServer(signal: "SIGTERM" | "SIGKILL"): Promise<void> {
  const running = daemon;
  daemon = undefined;
  if (!running || running.exitCode !== null) return;
  running.removeAllListeners("exit");
  const gone = new Promise((done) => running.once("exit", done));
  // On orderly shutdown the main process sends "closing" through the relay.
  // Killing the group here would terminate that relay ahead of the message.
  if (signal === "SIGKILL") process.kill(-running.pid!, signal);
  else running.kill(signal);
  await gone;
  if (signal === "SIGKILL") await new Promise((done) => setTimeout(done, 500));
}

test.skip(!voiceServerAvailable, `No voice server with invid-relay at ${serverDir}`);
test.describe.configure({ mode: "serial" });
test.use({
  viewport: { width: 1280, height: 800 },
  ignoreHTTPSErrors: true,
  launchOptions: {
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--auto-select-desktop-capture-source=Entire screen"],
  },
});

test.beforeAll(async () => {
  if (!voiceServerAvailable) return;
  dataDir = mkdtempSync(join(tmpdir(), "invid-voice-outage-e2e-"));
  keysFile = join(dataDir, "keys.json");
  writeFileSync(keysFile, JSON.stringify({ keys: [{ kty: "OKP", crv: "Ed25519", x: jwk.x, kid }] }));
  const [clientPort, panelPort] = await freePorts(2);
  const cli = (...args: string[]) => {
    const run = spawnSync(process.execPath, ["src/main.ts", "--data", dataDir, ...args], { cwd: serverDir, encoding: "utf8" });
    if (run.status !== 0) throw new Error(`voice server ${args.join(" ")}: ${run.stderr || run.stdout}`);
    return run.stdout.trim();
  };
  cli("set", "clientPort", String(clientPort));
  cli("set", "panelPort", String(panelPort));
  cli("set", "publicIp", "127.0.0.1");
  cli("set", "serverName", SERVER);
  address = `127.0.0.1:${clientPort}`;
  panel = `http://127.0.0.1:${panelPort}`;
  setupCode = cli("setup-code");
  await startServer();
});

// Every test finds the server up, whatever the one before did to it.
test.beforeEach(async () => {
  if (!daemon || daemon.exitCode !== null) await startServer();
});

const opened: BrowserContext[] = [];
test.afterEach(async () => {
  for (const context of opened.splice(0)) await context.close().catch(() => undefined);
});

test.afterAll(async () => {
  await stopServer("SIGTERM");
  if (dataDir) rmSync(dataDir, { recursive: true, force: true });
});

/** What a page did while it was watched: requests, WebSockets opened, errors and unhandled rejections. */
interface Watch {
  requests: number;
  sockets: number;
  errors: string[];
}

/** The app signed in as `user`, on a mocked Invid.au, counting what it does. */
async function openApp(browser: Browser, user: User, into?: BrowserContext, target = address): Promise<{ page: Page; watch: Watch }> {
  const context = into ?? await browser.newContext();
  if (!into) opened.push(context);
  const page = await context.newPage();
  const watch: Watch = { requests: 0, sockets: 0, errors: [] };
  await attachEngine(page, Number(target.split(":")[1]), join(dataDir, "tls", "self-signed.crt"), () => watch.sockets++);
  page.on("request", () => void (watch.requests += 1));
  page.on("websocket", () => void (watch.sockets += 1));
  page.on("pageerror", (error) => void watch.errors.push(`page error: ${error.message}`));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    const text = message.text();
    watch.errors.push(text.startsWith("unhandled rejection") ? text : `console: ${text}`);
  });
  await page.addInitScript((account) => {
    localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: account }));
    if (!localStorage.getItem("invid.voice.prefs")) {
      localStorage.setItem("invid.voice.prefs", JSON.stringify({ noiseSuppression: false, autoGainControl: false }));
    }
    window.addEventListener("unhandledrejection", (event) => console.error(`unhandled rejection: ${String(event.reason?.message ?? event.reason)}`));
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
  await expect(page.getByRole("button", { name: "Voice", exact: true })).toBeVisible();
  return { page, watch };
}

async function connect(page: Page) {
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await page.getByRole("button", { name: "Connect to a server", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("region", { name: SERVER })).toBeVisible();
  await expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
}

async function startSharing(page: Page) {
  await page.getByRole("button", { name: "More voice options" }).click();
  await page.getByRole("menu", { name: "Voice options" }).getByRole("menuitem", { name: "Share your screen" }).click();
  await page.getByRole("dialog", { name: "Share your screen" }).getByRole("button", { name: "Go live" }).click();
  await expect(page.getByRole("group", { name: "Voice" }).getByText("Live", { exact: true })).toBeVisible({ timeout: 20_000 });
}

/**
 * Measures, from now on, how late a 50 ms timer and animation frames run on
 * the page's main thread: a frozen window shows as a long gap. Calling it
 * again starts the measurement over.
 */
function sampleStalls(page: Page) {
  return page.evaluate(() => {
    const host = window as unknown as { stalls?: Stalls & { lastTick: number; lastFrame: number } };
    if (host.stalls) {
      Object.assign(host.stalls, { worstTimer: 0, worstFrame: 0, ticks: 0, lastTick: performance.now(), lastFrame: performance.now() });
      return;
    }
    const stalls = (host.stalls = { worstTimer: 0, worstFrame: 0, ticks: 0, lastTick: performance.now(), lastFrame: performance.now() });
    window.setInterval(() => {
      const now = performance.now();
      stalls.worstTimer = Math.max(stalls.worstTimer, now - stalls.lastTick - 50);
      stalls.ticks += 1;
      stalls.lastTick = now;
    }, 50);
    const onFrame = (now: number) => {
      stalls.worstFrame = Math.max(stalls.worstFrame, now - stalls.lastFrame);
      stalls.lastFrame = now;
      requestAnimationFrame(onFrame);
    };
    requestAnimationFrame(onFrame);
  });
}

interface Stalls {
  /** The most a timer ran late, and an animation frame took, in ms. */
  worstTimer: number;
  worstFrame: number;
  ticks: number;
}

const readStalls = (page: Page) => page.evaluate(() => {
  const { worstTimer, worstFrame, ticks } = (window as unknown as { stalls: Stalls }).stalls;
  return { worstTimer, worstFrame, ticks };
});

/** What a page did since `before` was taken with `snapshot`. */
const snapshot = (watch: Watch): Watch => ({ ...watch, errors: [...watch.errors] });
const since = (watch: Watch, before: Watch) => ({
  requests: watch.requests - before.requests,
  sockets: watch.sockets - before.sockets,
  thrown: watch.errors.slice(before.errors.length).filter((error) => !error.startsWith("console:")),
});

/**
 * A TCP and QUIC relay in front of the server's client port. `drop()` stands in for
 * the network going: connections stay open but nothing gets through either
 * way, and new ones are taken but never reach the server, which is what the
 * app's loopback tunnel shows the page when the server stops answering.
 */
async function relay(target: string) {
  const [host, port] = [target.split(":")[0], Number(target.split(":")[1])];
  let dropped = false;
  const sockets = new Set<Socket>();
  const server = createNetServer((page) => {
    sockets.add(page);
    page.on("close", () => sockets.delete(page));
    page.on("error", () => undefined);
    if (dropped) return;
    const upstream = connectTcp(port, host);
    sockets.add(upstream);
    upstream.on("close", () => {
      sockets.delete(upstream);
      if (!dropped) page.destroy();
    });
    upstream.on("error", () => undefined);
    page.on("close", () => { if (!dropped) upstream.destroy(); });
    page.on("data", (chunk) => { if (!dropped) upstream.write(chunk); });
    upstream.on("data", (chunk) => { if (!dropped) page.write(chunk); });
  });
  const [listen] = await freePorts(1);
  await new Promise<void>((done) => server.listen(listen, "127.0.0.1", done));
  const udp = createSocket("udp4");
  let client: number | undefined;
  udp.on("message", (bytes, from) => {
    if (dropped || from.address !== "127.0.0.1") return;
    if (from.port === port) {
      if (client !== undefined) udp.send(bytes, client, "127.0.0.1");
    } else {
      client = from.port;
      udp.send(bytes, port, host);
    }
  });
  await new Promise<void>((done, fail) => {
    udp.once("error", fail);
    udp.bind(listen, "127.0.0.1", done);
  });
  return {
    address: `127.0.0.1:${listen}`,
    drop: () => void (dropped = true),
    close: () => {
      for (const socket of sockets) socket.destroy();
      udp.close();
      server.close();
    },
  };
}

test("a connection that goes silent is noticed and reconnecting starts, without a stall", async ({ browser }) => {
  test.setTimeout(120_000);
  const through = await relay(address);
  const { page, watch } = await openApp(browser, newUser("ana"), undefined, through.address);
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await page.getByRole("button", { name: "Connect to a server", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(through.address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("region", { name: SERVER })).toBeVisible();
  await expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });

  await sampleStalls(page);
  const before = snapshot(watch);
  through.drop();
  // Before the fix this never came: the page went on showing a live server
  // that answered nothing. A request goes out after 10 s of quiet and is
  // given 10 s more.
  await expect(page.getByText(RECONNECTING).first()).toBeVisible({ timeout: 45_000 });
  expect((await readStalls(page)).worstTimer).toBeLessThan(1_000);
  const done = since(watch, before);
  expect(done.requests).toBeLessThan(30);
  expect(done.thrown).toEqual([]);
  through.close();
  await page.context().close();
});

test("a connection lost while the computer is offline waits for it to be online, then reconnects at once", async ({ browser }) => {
  test.setTimeout(120_000);
  const { page, watch } = await openApp(browser, newUser("ana"));
  await connect(page);
  await page.context().setOffline(true);
  await stopServer("SIGKILL");
  await expect(page.getByText("Waiting for your internet connection")).toBeVisible({ timeout: 10_000 });
  // Paused: no attempts go out, however long it waits.
  const before = watch.requests;
  await page.waitForTimeout(12_000);
  expect(watch.requests - before).toBe(0);

  await startServer();
  await page.context().setOffline(false);
  // Online again: the attempt runs straight away, not after a wait.
  await expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 15_000 });
  await page.context().close();
});

for (const signal of ["SIGTERM", "SIGKILL"] as const) {
  test(`the window keeps responding while the server is down (${signal}) and the connection comes back`, async ({ browser }) => {
    test.setTimeout(150_000);
    const { page: anaPage, watch: anaWatch } = await openApp(browser, newUser("ana"));
    const { page: benPage, watch: benWatch } = await openApp(browser, newUser("ben"));
    await connect(anaPage);
    await connect(benPage);
    // Text loaded on both sides, and a screen share running.
    const anaBox = anaPage.getByRole("textbox", { name: "Message Lobby" });
    await anaBox.fill(`before the outage (${signal})`);
    await anaBox.press("Enter");
    for (const page of [anaPage, benPage]) await expect(page.getByRole("log", { name: "Lobby text chat" }).locator(".line").first()).toBeVisible();
    await startSharing(anaPage);
    await expect(benPage.getByLabel("Screen shares")).toContainText("ana's screen", { timeout: 20_000 });

    await Promise.all([sampleStalls(anaPage), sampleStalls(benPage)]);
    const anaBefore = snapshot(anaWatch);
    const benBefore = snapshot(benWatch);
    await stopServer(signal);
    await expect(anaPage.getByText(RECONNECTING).first()).toBeVisible({ timeout: 10_000 });

    // 20 seconds down, then the window must have kept up throughout. The
    // backoff's attempts in that time are 2 s, 5 s and 10 s apart: a handful.
    await anaPage.waitForTimeout(20_000);
    for (const [name, page, watch, before] of [["ana", anaPage, anaWatch, anaBefore], ["ben", benPage, benWatch, benBefore]] as const) {
      const stalls = await readStalls(page);
      const done = since(watch, before);
      expect(stalls.worstTimer, `${name}'s main thread stalled`).toBeLessThan(1_000);
      expect(stalls.worstFrame, `${name}'s page stopped drawing`).toBeLessThan(1_000);
      expect(stalls.ticks, `${name}'s timers kept running`).toBeGreaterThan(300);
      expect(done.requests, `${name} sent a retry storm`).toBeLessThan(30);
      expect(done.sockets, `${name} opened a socket storm`).toBeLessThan(10);
      expect(done.thrown, `${name} threw`).toEqual([]);
    }
    // Still answering input while the server is gone.
    await anaPage.getByRole("button", { name: "Messages", exact: true }).click();
    await expect(anaPage.getByRole("button", { name: "Messages", exact: true })).toHaveAttribute("aria-current", "page");
    await anaPage.getByRole("button", { name: "Voice", exact: true }).click();

    // The server comes back: both are reconnected without doing anything, back in voice.
    await Promise.all([sampleStalls(anaPage), sampleStalls(benPage)]);
    await startServer();
    for (const page of [anaPage, benPage]) {
      await expect(page.getByRole("region", { name: SERVER })).toBeVisible({ timeout: 45_000 });
    }
    await anaPage.waitForTimeout(5_000);
    for (const [name, page] of [["ana", anaPage], ["ben", benPage]] as const) {
      expect((await readStalls(page)).worstTimer, `${name}'s main thread stalled reconnecting`).toBeLessThan(1_000);
    }
    for (const page of [anaPage, benPage]) {
      await expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 30_000 });
    }
    await anaPage.context().close();
    await benPage.context().close();
  });
}

// ---------------------------------------------------------------------------
// The connection-state panes: what voice mode's main area, the sidebar, the
// voice bar and the title bar say while a connection is made, lost, won back
// or ended. Screenshots go to SCREENSHOT_DIR when it is set.
// ---------------------------------------------------------------------------

const shot = async (page: Page, name: string) => {
  if (!process.env.SCREENSHOT_DIR) return;
  await page.waitForTimeout(150);
  await page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/${name}.png` });
};

const sidebar = (page: Page) => page.getByRole("complementary", { name: "Voice server" });
const voiceBar = (page: Page) => page.getByRole("group", { name: "Voice" });
const voiceButton = (page: Page) => page.getByRole("button", { name: "Voice", exact: true });
const pane = (page: Page, title: string) => page.getByRole("region", { name: title, exact: true });
const connected = (page: Page) => expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 30_000 });

/** The server's web panel, signed in (the first call sets its password). */
async function operator(): Promise<APIRequestContext> {
  const api = await httpClient.newContext({ baseURL: panel });
  const setup = await api.post("/api/setup", { data: { code: setupCode, password: "panel-password-1" } });
  if (!setup.ok()) expect((await api.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  return api;
}

test("reconnecting pane: attempts, countdown, the channel to rejoin, Retry now and Disconnect", async ({ browser }) => {
  test.setTimeout(120_000);
  const user = newUser("ana");
  const { page } = await openApp(browser, user);
  await connect(page);
  await stopServer("SIGKILL");

  const card = pane(page, "Server disconnected");
  await expect(card).toBeVisible({ timeout: 15_000 });
  await expect(card.locator(".vstate__title")).toContainText("Server disconnected");
  await expect(card.locator("strong")).toHaveText(SERVER);
  await expect(card.locator("small")).toHaveText(address);
  const status = card.getByRole("status");
  await expect(status).toHaveText("Awaiting connect retry 1 of 15");
  await expect(card.locator(".vstate__countdown")).toHaveText(/^Next try in \d+s$/);
  await expect(card.locator(".vstate__tick")).toHaveCount(15);
  await expect(card.locator(".vstate__tick.is-current")).toHaveCount(1);
  await expect(card).toContainText("You'll rejoin Lobby as soon as the connection is back.");
  await expect(card.getByRole("button", { name: "Retry now" })).toBeEnabled();
  await shot(page, "90-vstate-reconnecting");

  // Elsewhere on screen: sidebar, voice bar and the Voice button say the same in brief.
  await expect(sidebar(page)).toContainText("Reconnecting · attempt 1 of 15");
  await expect(sidebar(page).locator(".vchannels--empty")).toContainText("Channels and people come back once you're reconnected.");
  await expect(page.getByRole("navigation", { name: "Channels" })).toHaveCount(0);
  await expect(sidebar(page).getByRole("img", { name: "Reconnecting" })).toBeVisible();
  await expect(voiceBar(page)).toContainText("Reconnecting…");
  await expect(voiceButton(page)).toHaveAttribute("title", /reconnecting/);

  // The first attempt goes out after 2 s, fails, and the count moves on.
  await expect(status).toHaveText(/Reconnecting… attempt 1 of 15|Awaiting connect retry 2 of 15/);
  await expect(status).toHaveText("Awaiting connect retry 2 of 15");
  await expect(sidebar(page)).toContainText("Reconnecting · attempt 2 of 15");
  await expect(card.locator(".vstate__tick.is-used")).toHaveCount(1);

  // Retry now goes at once, and the button is off while the attempt runs (held here by a slow server).
  let release!: () => void;
  const held = new Promise<void>((done) => { release = done; });
  await page.route("**/api/info", async (route) => {
    await held;
    await route.abort();
  });
  const retry = card.getByRole("button", { name: "Retry now" });
  await retry.click();
  await expect(status).toHaveText("Reconnecting… attempt 2 of 15");
  await expect(card.locator(".vstate__countdown")).toHaveText("Trying now");
  await expect(retry).toBeDisabled();
  await shot(page, "91-vstate-trying");
  release();
  await expect(status).toHaveText("Awaiting connect retry 3 of 15");
  await expect(retry).toBeEnabled();
  await page.unroute("**/api/info");

  // Retry now with nothing held: an attempt runs straight away, well before the 10 s wait is up.
  await retry.click();
  await expect(status).toHaveText(/Reconnecting… attempt 3 of 15|Awaiting connect retry 4 of 15/);
  await expect(status).toHaveText("Awaiting connect retry 4 of 15", { timeout: 5_000 });

  // Disconnect leaves for the Connect card, for the saved server.
  await card.getByRole("button", { name: "Disconnect" }).click();
  await expect(card).toHaveCount(0);
  const connectCard = page.getByRole("region", { name: SERVER, exact: true });
  await expect(connectCard.getByRole("button", { name: "Connect", exact: true })).toBeVisible();
  await expect(voiceBar(page)).toHaveCount(0);
  await expect(sidebar(page)).toContainText(`Saved server · ${address}`);
});

test("giving up: fifteen failed attempts end in Couldn't reconnect, and Try again rejoins the channel", async ({ browser }) => {
  test.setTimeout(150_000);
  const { page } = await openApp(browser, newUser("ana"));
  await connect(page);
  await stopServer("SIGKILL");
  const card = pane(page, "Server disconnected");
  await expect(card).toBeVisible({ timeout: 15_000 });

  // Waiting would take about six minutes; Retry now makes each attempt at once, and each failure counts.
  const gaveUp = pane(page, "Couldn't reconnect");
  const started = Date.now();
  let clicks = 0;
  // A click can finish before the previous attempt leaves the UI. Wait
  // for each attempt to advance so a slow engine cannot spend the click budget.
  const status = card.getByRole("status");
  while (!(await gaveUp.isVisible()) && clicks < 15) {
    await expect(status.or(gaveUp)).toContainText(/Awaiting connect retry|Couldn't reconnect/, { timeout: 15_000 });
    if (await gaveUp.isVisible()) break;
    const current = await status.innerText();
    await card.getByRole("button", { name: "Retry now" }).click();
    clicks += 1;
    await expect(status.or(gaveUp)).not.toHaveText(current, { timeout: 15_000 });
  }
  await expect(gaveUp).toBeVisible();
  console.log(`gave up after ${clicks} Retry now clicks in ${Math.round((Date.now() - started) / 1000)} s`);
  await expect(gaveUp.getByRole("status")).toHaveText("Tried 15 times without success");
  await expect(gaveUp.locator(".vstate__title")).toContainText("Couldn't reconnect");
  await expect(gaveUp).toContainText(`${SERVER} may be offline, or your internet connection may be down.`);
  await expect(gaveUp.locator(".vstate__ticks.is-spent .vstate__tick.is-used")).toHaveCount(15);
  await expect(gaveUp.locator(".vstate__countdown")).toHaveCount(0);
  await expect(gaveUp.getByRole("button", { name: "Close" })).toBeVisible();
  await expect(gaveUp.getByRole("button", { name: "Disconnect" })).toHaveCount(0);
  // The voice bar stays, saying the connection is lost, with Mute and Deafen off.
  await expect(voiceBar(page)).toContainText("Connection lost");
  await expect(voiceBar(page).getByRole("button", { name: /^(Mute|Unmute)/ })).toBeDisabled();
  await expect(voiceBar(page).getByRole("button", { name: /^(Deafen|Undeafen)/ })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Voice", exact: true })).toHaveAttribute("title", /connection lost/);
  await expect(page.locator(".tool__dot--danger")).toBeVisible();
  await expect(sidebar(page)).toContainText("Connection lost");
  await expect(sidebar(page).getByRole("img", { name: "Connection lost" })).toBeVisible();
  await shot(page, "92-vstate-gave-up");

  await startServer();
  await gaveUp.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("region", { name: SERVER, exact: true })).toBeVisible({ timeout: 30_000 });
  await connected(page);
  await expect(voiceBar(page)).toContainText("Lobby");
  await expect(gaveUp).toHaveCount(0);
});

test("no internet: grey pane, no attempts counted, Try now runs one, and going online resumes", async ({ browser }) => {
  test.setTimeout(120_000);
  const { page, watch } = await openApp(browser, newUser("ana"));
  await connect(page);
  await stopServer("SIGKILL");
  await expect(pane(page, "Server disconnected")).toBeVisible({ timeout: 15_000 });
  await page.context().setOffline(true);

  const card = pane(page, "No internet connection");
  await expect(card).toBeVisible({ timeout: 10_000 });
  await expect(card.getByRole("status")).toHaveText("Waiting for your internet connection");
  await expect(card.locator(".vstate--idle")).toBeVisible();
  await expect(card.locator(".vstate__tick")).toHaveCount(0);
  await expect(card.locator(".vstate__countdown")).toHaveCount(0);
  await expect(card).toContainText("It reconnects as soon as your connection is back.");
  await expect(sidebar(page)).toContainText("Waiting for internet");
  await expect(sidebar(page).getByRole("img", { name: "Waiting for internet" })).toBeVisible();
  await expect(voiceBar(page)).toContainText("No internet");
  await expect(voiceButton(page)).toHaveAttribute("title", /waiting for internet/);
  await shot(page, "93-vstate-no-internet");

  // Nothing is tried and nothing counted while it waits; Try now runs one attempt that doesn't count either.
  const before = watch.requests;
  await page.waitForTimeout(6_000);
  expect(watch.requests - before).toBe(0);
  await card.getByRole("button", { name: "Try now" }).click();
  await page.waitForTimeout(1_000);
  await expect(card).toBeVisible();
  await expect(card.getByRole("status")).toHaveText("Waiting for your internet connection");
  await expect(card.getByRole("status")).not.toContainText("of 15");

  await startServer();
  await page.context().setOffline(false);
  await expect(card).toHaveCount(0, { timeout: 20_000 });
  await connected(page);
});

test("server restarting: the pane shows the server's message, keeps the headline through a failed attempt, and reconnects", async ({ browser }) => {
  test.setTimeout(150_000);
  const { page } = await openApp(browser, newUser("ana"));
  await connect(page);

  // A restart from the panel: the server says why it is closing, and is back within a few seconds.
  const api = await operator();
  expect((await api.post("/api/restart", { data: {} })).ok()).toBe(true);
  const card = pane(page, "Server restarting");
  await expect(card).toBeVisible({ timeout: 10_000 });
  await expect(card.getByRole("status")).toContainText(`${SERVER} is restarting`);
  await expect(card.locator(".vstate__quote")).toContainText("Message from the server");
  await expect(card.locator(".vstate__quote")).toContainText("The server is restarting.");
  await expect(card).toContainText("You'll be reconnected automatically and put back in your channel.");
  await expect(voiceBar(page)).toContainText("Restarting…");
  await expect(sidebar(page)).toContainText("Restarting · reconnecting automatically");
  await shot(page, "94-vstate-restarting");
  await expect(card).toHaveCount(0, { timeout: 30_000 });
  await connected(page);

  // A shutdown that stays down: the headline stays, and the attempts show once one has failed.
  await stopServer("SIGTERM");
  await expect(card).toBeVisible({ timeout: 10_000 });
  await expect(card.locator(".vstate__quote")).toContainText("The server is shutting down.");
  await expect(card.locator(".vstate__attempt")).toHaveText(/Awaiting connect retry 2 of 15|Reconnecting… attempt 2 of 15/, { timeout: 15_000 });
  await expect(card.getByRole("status")).toContainText(`${SERVER} is restarting`);
  await expect(sidebar(page)).toContainText("Reconnecting · attempt 2 of 15");
  await expect(voiceBar(page)).toContainText("Reconnecting…");
  await startServer();
  await expect(card).toHaveCount(0, { timeout: 45_000 });
  await connected(page);
});

test("kicked: the reason is in the quote box, and Connect again connects", async ({ browser }) => {
  test.setTimeout(90_000);
  const user = newUser("ana");
  const { page } = await openApp(browser, user);
  await connect(page);
  const api = await operator();
  expect((await api.post(`/api/members/${user.id}/kick`, { data: { reason: "away too long" } })).ok()).toBe(true);

  const card = pane(page, "Kicked");
  await expect(card).toBeVisible({ timeout: 10_000 });
  await expect(card.getByRole("status")).toHaveText(`You were kicked from ${SERVER}`);
  await expect(card.locator(".vstate__quote")).toHaveText("Reasonaway too long");
  await expect(card.locator(".vstate--danger")).toBeVisible();
  await expect(card.getByRole("button", { name: "Close" })).toBeVisible();
  await expect(sidebar(page)).toContainText("Disconnected · kicked");
  await expect(voiceBar(page)).toHaveCount(0);
  await shot(page, "95-vstate-kicked");

  await card.getByRole("button", { name: "Connect again" }).click();
  await expect(page.getByRole("region", { name: SERVER, exact: true })).toBeVisible({ timeout: 20_000 });
  await connected(page);
  await expect(card).toHaveCount(0);
});

test("banned: the reason shows, Close goes to the Connect card, and removing the server asks first", async ({ browser }) => {
  test.setTimeout(90_000);
  const user = newUser("ana");
  const { page } = await openApp(browser, user);
  const savedServers = () => page.evaluate(id =>
    JSON.parse(localStorage.getItem(`invid.voice.servers.${id}`) ?? "[]"), user.id);
  await connect(page);
  const api = await operator();
  try {
    expect((await api.post(`/api/members/${user.id}/ban`, { data: { reason: "spamming the lobby" } })).ok()).toBe(true);
    const card = pane(page, "Banned");
    await expect(card).toBeVisible({ timeout: 10_000 });
    await expect(card.getByRole("status")).toHaveText(`You were banned from ${SERVER}`);
    await expect(card.locator(".vstate__quote")).toHaveText("Reasonspamming the lobby");
    await expect(card.getByRole("button", { name: "Connect again" })).toHaveCount(0);
    await expect(sidebar(page)).toContainText("Banned");
    await shot(page, "96-vstate-banned");

    // Close leaves for the Connect card; the server stays saved.
    await card.getByRole("button", { name: "Close" }).click();
    await expect(card).toHaveCount(0);
    const connectCard = page.getByRole("region", { name: SERVER, exact: true });
    await expect(connectCard.getByRole("button", { name: "Connect", exact: true })).toBeVisible();
    expect(await savedServers()).toHaveLength(1);

    // Trying again is refused in the connect dialog, with the reason.
    await connectCard.getByRole("button", { name: "Connect", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
    await expect(dialog.getByRole("alert")).toContainText("You are banned from this server: spamming the lobby");
    await dialog.getByRole("button", { name: "Cancel" }).click();

    // Unbanned and connected, then banned again: the pane is back, and this time the server is removed, after asking.
    expect((await api.delete(`/api/bans/${user.id}`)).ok()).toBe(true);
    await connectCard.getByRole("button", { name: "Connect", exact: true }).click();
    await connected(page);
    expect((await api.post(`/api/members/${user.id}/ban`, { data: { reason: "again" } })).ok()).toBe(true);
    await expect(card).toBeVisible({ timeout: 10_000 });
    await expect(card.locator(".vstate__quote")).toHaveText("Reasonagain");
    await card.getByRole("button", { name: "Remove from saved servers" }).click();
    const confirm = page.getByRole("dialog", { name: "Remove saved server" });
    await expect(confirm).toContainText(`Remove ${SERVER} (${address}) from your saved servers?`);
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(card).toBeVisible();
    expect(await savedServers()).toHaveLength(1);
    await card.getByRole("button", { name: "Remove from saved servers" }).click();
    await page.getByRole("dialog", { name: "Remove saved server" }).getByRole("button", { name: "Remove" }).click();
    await expect(card).toHaveCount(0);
    await expect(sidebar(page)).toContainText("No saved servers yet");
    expect(await savedServers()).toHaveLength(0);
  } finally {
    await api.delete(`/api/bans/${user.id}`);
  }
});

test("connected elsewhere: a second window of the same device takes the connection, and Connect here takes it back", async ({ browser }) => {
  test.setTimeout(120_000);
  const user = newUser("ana");
  const { page: first } = await openApp(browser, user);
  await connect(first);
  // Same browser profile, so the same device: a second window of the app.
  const { page: second } = await openApp(browser, user, first.context());
  await second.getByRole("button", { name: "Voice", exact: true }).click();
  await second.getByRole("dialog", { name: "Sync your saved servers?" })
    .getByRole("button", { name: "Cancel" }).click({ timeout: 10_000 });
  await second.getByRole("region", { name: SERVER, exact: true }).getByRole("button", { name: "Connect", exact: true }).click();
  await expect(second.getByRole("region", { name: SERVER, exact: true })).toBeVisible({ timeout: 20_000 });

  const card = pane(first, "Connected elsewhere");
  await expect(card).toBeVisible({ timeout: 15_000 });
  await expect(card.getByRole("status")).toHaveText("This device connected from another window");
  await expect(card.locator(".vstate--warn")).toBeVisible();
  await expect(card).toContainText("Only one window on a device can be connected to a server");
  await expect(sidebar(first)).toContainText("Disconnected · open in another window");
  await shot(first, "97-vstate-elsewhere");

  await card.getByRole("button", { name: "Connect here" }).click();
  await expect(first.getByRole("region", { name: SERVER, exact: true })).toBeVisible({ timeout: 20_000 });
  await connected(first);
  await expect(pane(second, "Connected elsewhere")).toBeVisible({ timeout: 15_000 });
});

test("password changed: the pane asks for the new one, a wrong one is refused, Enter connects", async ({ browser }) => {
  test.setTimeout(150_000);
  const { page } = await openApp(browser, newUser("ana"));
  await connect(page);
  const api = await operator();
  try {
    expect((await api.put("/api/settings", { data: { serverPassword: "new-secret-1" } })).ok()).toBe(true);
    // The change shows when the connection is made again: a shutdown and start does it.
    await stopServer("SIGTERM");
    await startServer();
    const card = pane(page, "Password changed");
    await expect(card).toBeVisible({ timeout: 45_000 });
    await expect(card.getByRole("status")).toHaveText(`${SERVER} needs its new password`);
    const field = card.getByLabel("Server password");
    await expect(field).toBeFocused();
    await expect(card.getByRole("button", { name: "Connect", exact: true })).toBeDisabled();
    await expect(sidebar(page)).toContainText("Disconnected · password needed");
    await shot(page, "98-vstate-password");

    await field.fill("not-it");
    await field.press("Enter");
    // A wrong one is refused in the connect dialog the pane hands over to.
    const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
    await expect(dialog.getByRole("alert")).toHaveText("That password is wrong.", { timeout: 20_000 });
    await dialog.getByLabel("Server password").fill("new-secret-1");
    await dialog.getByRole("button", { name: "Connect" }).click();
    await expect(page.getByRole("region", { name: SERVER, exact: true })).toBeVisible({ timeout: 20_000 });
    await connected(page);

    // Changed again while connected with the old one: the pane says that one isn't accepted any more.
    // The panel's sign-in doesn't survive the restart.
    expect((await (await operator()).put("/api/settings", { data: { serverPassword: "new-secret-2" } })).ok()).toBe(true);
    await stopServer("SIGTERM");
    await startServer();
    await expect(card.getByRole("status")).toHaveText(`${SERVER} didn't accept that password`, { timeout: 45_000 });
    await expect(card).toContainText("Check the password with the server's owner and try again.");
    await shot(page, "99-vstate-password-wrong");
    await card.getByLabel("Server password").fill("new-secret-2");
    await card.getByLabel("Server password").press("Enter");
    await expect(page.getByRole("region", { name: SERVER, exact: true })).toBeVisible({ timeout: 20_000 });
    await connected(page);
  } finally {
    await (await operator()).put("/api/settings", { data: { serverPassword: null } });
  }
});

test("voice offline: the banner, a disabled Join voice and the voice bar say so while text goes on", async ({ browser }) => {
  test.setTimeout(90_000);
  const { page } = await openApp(browser, newUser("ana"));
  await connect(page);
  const api = await operator();
  try {
    expect((await api.post("/api/voice", { data: { action: "stop" } })).ok()).toBe(true);
    const banner = page.getByRole("status").filter({ hasText: "Voice is offline on this server." });
    await expect(banner).toBeVisible({ timeout: 15_000 });
    await expect(banner).toContainText("Text channels still work.");
    await expect(voiceBar(page)).toContainText("Voice is offline");
    await expect(sidebar(page)).toContainText("voice is offline");
    await shot(page, "100-vstate-voice-offline");
    // Out of voice, Join voice is off with the reason; text still sends.
    const leave = page.getByRole("button", { name: "Leave voice" });
    if (await leave.isVisible()) await leave.click();
    await expect(page.getByRole("button", { name: "Join voice" })).toBeDisabled();
    await expect(page.getByRole("button", { name: "Join voice" })).toHaveAttribute("title", "Voice is offline on this server");
    const box = page.getByRole("textbox", { name: "Message Lobby" });
    await box.fill("text still works");
    await box.press("Enter");
    await expect(page.getByRole("log", { name: "Lobby text chat" })).toContainText("text still works", { timeout: 20_000 });
  } finally {
    await api.post("/api/voice", { data: { action: "start" } });
  }
  await expect(page.getByRole("status").filter({ hasText: "Voice is offline on this server." })).toHaveCount(0, { timeout: 30_000 });
  await expect(page.getByRole("button", { name: "Join voice" })).toBeEnabled({ timeout: 15_000 });
});
