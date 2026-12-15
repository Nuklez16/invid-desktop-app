// Two people on a real voice server: connect, talk, chat, share a screen and
// moderate. The server is the invid-voice-server checkout beside this one
// (or INVID_VOICE_SERVER_DIR) with its invid-relay binary; the test is
// skipped when that is not there. Invid.au is mocked, including the voice
// pass, which is signed with a key the test server is told to trust.
//
// In a browser the app reaches the server directly over TLS, so the native
// tunnel and its certificate prompt are not covered here (see
// src-tauri/src/tunnel.rs and its tests).

import { attachEngine, voiceSecured } from "./previewEngine";
import { readdirSync, readFileSync } from "node:fs";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { createServer } from "node:net";
import { crc32, deflateSync } from "node:zlib";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, request as httpClient, test, type Browser, type BrowserContext, type Page } from "@playwright/test";

const serverDir = resolve(process.env.INVID_VOICE_SERVER_DIR ?? join(import.meta.dirname, "..", "..", "..", "invid-voice-server"));
const available = existsSync(join(serverDir, "src", "main.ts")) && existsSync(join(serverDir, "bin", process.platform === "win32" ? "invid-relay.exe" : "invid-relay"));

const ana = { id: 1, username: "ana" };
const ben = { id: 2, username: "ben" };

// The stand-in for Invid.au's signing key.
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

let daemon: ChildProcess | undefined;
let dataDir = "";
let address = "";
let privilegeKey = "";
let panel = "";
let setupCode = "";
let passesIssued = 0;

test.skip(!available, `No voice server with invid-relay at ${serverDir}`);
test.describe.configure({ mode: "serial" });
test.use({
  actionTimeout: 20_000,
  viewport: { width: 1280, height: 800 },
  // The test server's certificate is self-signed.
  ignoreHTTPSErrors: true,
  launchOptions: {
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
    // Headless Chromium hides scrollbars; these screens should show them as the app does.
    ignoreDefaultArgs: ["--hide-scrollbars"],
    // A beeping microphone and a screen to share, granted without a prompt.
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--auto-select-desktop-capture-source=Entire screen"],
  },
});

test.beforeAll(async () => {
  dataDir = mkdtempSync(join(tmpdir(), "invid-voice-e2e-"));
  const keys = join(dataDir, "keys.json");
  writeFileSync(keys, JSON.stringify({ keys: [{ kty: "OKP", crv: "Ed25519", x: jwk.x, kid }] }));
  const [clientPort, panelPort] = await freePorts(2);
  const cli = (...args: string[]) => {
    const run = spawnSync(process.execPath, ["src/main.ts", "--data", dataDir, ...args], { cwd: serverDir, encoding: "utf8" });
    if (run.status !== 0) throw new Error(`voice server ${args.join(" ")}: ${run.stderr || run.stdout}`);
    return run.stdout.trim();
  };
  cli("set", "clientPort", String(clientPort));
  cli("set", "panelPort", String(panelPort));
  cli("set", "publicIp", "127.0.0.1");
  cli("set", "serverName", "Friday Night Squad");
  privilegeKey = cli("privilege-key", "e2e");
  setupCode = cli("setup-code");
  panel = `http://127.0.0.1:${panelPort}`;
  address = `127.0.0.1:${clientPort}`;

  daemon = spawn(process.execPath, ["src/main.ts", "--data", dataDir, "--keys", keys], { cwd: serverDir });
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
    daemon!.stdout!.on("data", read);
    daemon!.stderr!.on("data", read);
    daemon!.once("exit", () => fail(new Error("The voice server stopped during startup")));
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

/**
 * Each person's browser profile, kept across tests as an install keeps its
 * encryption keys (in IndexedDB) between runs of the app.
 */
const profiles = new Map<number, BrowserContext>();

test.afterEach(async () => {
  // End the QUIC session while retaining the device's key store for the next launch.
  for (const profile of profiles.values()) {
    for (const page of profile.pages()) if (!page.isClosed()) await page.close();
  }
});

/** The app, signed in as `user` through a remembered session, on a mocked Invid.au. */
async function openApp(browser: Browser, user: typeof ana): Promise<Page> {
  let context = profiles.get(user.id);
  if (!context) {
    const made = await browser.newContext();
    made.on("close", () => { if (profiles.get(user.id) === made) profiles.delete(user.id); });
    profiles.set(user.id, (context = made));
  }
  for (const open of context.pages()) await open.close();
  const page = await context.newPage();
  await attachEngine(page, Number(address.split(":")[1]), join(dataDir, "tls", "self-signed.crt"));
  await page.addInitScript((account) => {
    // Settings and saved servers start afresh in each test; the device's keys stay.
    if (!sessionStorage.getItem("e2e.started")) {
      sessionStorage.setItem("e2e.started", "1");
      localStorage.clear();
    }
    localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: account }));
    // The preview engine generates a periodic tone, which noise suppression and
    // automatic gain learn to fade out as background noise. Off, the beep
    // stays a voice for as long as the test runs.
    if (!localStorage.getItem("invid.voice.prefs")) {
      localStorage.setItem("invid.voice.prefs", JSON.stringify({ noiseSuppression: false, autoGainControl: false }));
    }
  }, user);
  await page.route("**/uploads/avatars/**", (route) => route.fulfill({ status: 404 }));
  await page.route("**/mobile/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace("/mobile", "");
    const json = (body: object) => route.fulfill({ json: body });
    if (path === "/auth/refresh") return json({ accessToken: "access", refreshToken: "refresh-2" });
    if (path === "/voice/pass") {
      // The session token goes to Invid.au only; the server gets the pass.
      expect(request.headers().authorization).toBe("Bearer access");
      const { serverId } = request.postDataJSON() as { serverId: string };
      expect(serverId).toMatch(/^srv_[A-Za-z0-9]{24}$/);
      passesIssued += 1;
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
  return page;
}

/** Forgets a person's encryption keys, as a new install of the app would start without them. */
async function newDevice(page: Page) {
  await page.evaluate(() => new Promise<void>((resolve, reject) => {
    const removing = indexedDB.deleteDatabase("invid-e2ee");
    removing.onsuccess = () => resolve();
    removing.onerror = () => reject(removing.error);
    removing.onblocked = () => reject(new Error("The key store is still open"));
  }));
}

/** Voice mode, then a new server by address. */
async function connect(page: Page) {
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await page.getByRole("button", { name: "Connect to a server", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("region", { name: "Friday Night Squad" })).toBeVisible();
}

// Saved only when SCREENSHOT_DIR is set, like the other workflows.
const shot = async (page: Page, name: string) => {
  if (!process.env.SCREENSHOT_DIR) return;
  await page.waitForTimeout(150);
  await page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/${name}.png` });
};

const channels = (page: Page) => page.getByRole("navigation", { name: "Channels" });
// Whether someone shows as talking. The preview engine emits a tone every
// 750 ms and the indicator follows each beep, so these watch every frame:
// a single check can land in the gap between beeps.
async function talks(page: Page, name: string, timeout = 20_000) {
  await page.waitForFunction((who) => {
    const row = [...document.querySelectorAll('nav[aria-label="Channels"] button.vmember')].find((item) => item.getAttribute("aria-label")?.split(",")[0] === who);
    return Boolean(row?.getAttribute("aria-label")?.includes("talking"));
  }, name, { timeout, polling: "raf" }).catch(() => {
    throw new Error(`${name} never showed as talking`);
  });
}
/** Passes when the person does not show as talking at any point in two and a half seconds. */
async function silent(page: Page, name: string, timeout = 8_000) {
  const until = Date.now() + timeout;
  for (;;) {
    const heard = await page.evaluate((who) => new Promise<boolean>((resolve) => {
      const started = performance.now();
      const look = () => {
        const row = [...document.querySelectorAll('nav[aria-label="Channels"] button.vmember')].find((item) => item.getAttribute("aria-label")?.split(",")[0] === who);
        if (row?.getAttribute("aria-label")?.includes("talking")) resolve(true);
        else if (performance.now() - started > 2_500) resolve(false);
        else requestAnimationFrame(look);
      };
      look();
    }), name);
    if (!heard) return;
    if (Date.now() > until) throw new Error(`${name} kept showing as talking`);
  }
}

const person = (page: Page, name: string) => channels(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });

/** Settings from the account menu, optionally on a tab ("Voice audio", "Hotkeys"...). */
async function openSettings(page: Page, tab?: string) {
  await page.getByRole("button", { name: "Account menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings).toBeVisible();
  if (tab) await settings.getByRole("tab", { name: tab, exact: true }).click();
  return settings;
}

/** The voice bar's "More voice options" menu, open. */
async function voiceOptions(page: Page) {
  await page.getByRole("button", { name: "More voice options" }).click();
  return page.getByRole("menu", { name: "Voice options" });
}

/** Shares the screen through the voice bar's menu and its popover. */
async function startSharing(page: Page) {
  await (await voiceOptions(page)).getByRole("menuitem", { name: "Share your screen" }).click();
  await page.getByRole("dialog", { name: "Share your screen" }).getByRole("button", { name: "Go live" }).click();
  await expect(page.getByRole("group", { name: "Voice" }).getByText("Live", { exact: true })).toBeVisible({ timeout: 20_000 });
}

/** Stops sharing: the menu item now reads "Screen share (live)". */
async function stopSharing(page: Page) {
  await (await voiceOptions(page)).getByRole("menuitem", { name: "Screen share (live)" }).click();
  await page.getByRole("dialog", { name: "You're sharing" }).getByRole("button", { name: "Stop sharing" }).click();
}

/** Disconnects from the server through the voice bar's menu. */
async function disconnect(page: Page) {
  await (await voiceOptions(page)).getByRole("menuitem", { name: "Disconnect" }).click();
}

/** The channel actions menu, open. */
async function channelActions(page: Page) {
  await page.getByRole("button", { name: /^More channel actions/ }).click();
  return page.getByRole("menu", { name: "Channel actions" });
}

/** Opens the server log beside the chat from the channel actions menu. */
async function openLog(page: Page) {
  await (await channelActions(page)).getByRole("menuitem", { name: /^Server log/ }).click();
  const panel = page.getByRole("complementary", { name: "Server log" });
  await expect(panel).toBeVisible();
  return panel;
}

/** The server log's options menu, open. */
async function logOptions(page: Page) {
  await page.getByRole("complementary", { name: "Server log" }).getByRole("button", { name: "Server log options" }).click();
  return page.getByRole("menu", { name: "Server log options" });
}

test("two people connect, hear each other, chat, share a screen and an admin moderates", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);

  // An address that is not one is refused before anything is sent.
  // The Voice button switches to Voice mode; with no saved server it offers to connect.
  await expect(anaPage.getByRole("button", { name: "Messages" })).toHaveAttribute("aria-current", "page");
  await anaPage.getByRole("button", { name: "Voice", exact: true }).click();
  await expect(anaPage.getByRole("button", { name: "Voice", exact: true })).toHaveAttribute("aria-current", "page");
  await expect(anaPage.getByRole("complementary", { name: "Voice server" })).toContainText("No saved servers yet");
  await shot(anaPage, "19-voice-mode-empty");
  await anaPage.getByRole("button", { name: "Connect to a server", exact: true }).click();
  await shot(anaPage, "20-voice-connect");
  await anaPage.getByLabel("Server address").fill("not an address!");
  await anaPage.getByRole("dialog").getByRole("button", { name: "Connect" }).click();
  await expect(anaPage.getByRole("alert")).toContainText("Enter the server's address");
  await anaPage.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();

  // Connecting lands in the default channel with voice up.
  await connect(anaPage);
  await expect(channels(anaPage).getByRole("button", { name: /^Lobby/ })).toHaveAttribute("aria-current", "true");
  await expect(anaPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
  await expect(person(anaPage, "ana")).toBeVisible();
  await expect(anaPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  await expect(anaPage.getByRole("group", { name: "Voice" })).toContainText("Friday Night Squad");

  await connect(benPage);
  await expect(benPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
  await expect(person(anaPage, "ben")).toBeVisible();
  await expect(anaPage.getByText("2 online")).toBeVisible();
  expect(passesIssued).toBe(2);

  // Audio really flows through the native relay: the fake microphone's beeps light up
  // the other person as talking.
  await talks(anaPage, "ben", 20_000);
  // Talking is measured in the app from the audio, so a person's own
  // indicator lights too, and it goes out promptly when the voice stops.
  await talks(anaPage, "ana", 20_000);

  // Muting shows to everyone, and a muted microphone stops registering.
  await benPage.getByRole("button", { name: "Mute microphone" }).click();
  await expect(person(anaPage, "ben")).toHaveAccessibleName("ben, muted", { timeout: 2_000 });
  await expect(benPage.getByRole("button", { name: "Unmute microphone" })).toHaveAttribute("aria-pressed", "true");
  // Deafening shows as well; unmuting undoes both.
  await benPage.getByRole("button", { name: "Deafen", exact: true }).click();
  await expect(person(anaPage, "ben")).toHaveAccessibleName("ben, deafened");
  await benPage.getByRole("button", { name: "Unmute microphone" }).click();
  await expect(person(anaPage, "ben")).not.toHaveAccessibleName(/muted|deafened/);

  // Text in the channel reaches the other person and is rendered as text.
  await anaPage.getByLabel("Message Lobby").fill("<b>anyone</b> up for a scrim?");
  await anaPage.getByLabel("Message Lobby").press("Enter");
  const log = benPage.getByRole("log", { name: "Lobby text chat" });
  await expect(log).toContainText("<b>anyone</b> up for a scrim?");
  await expect(log.locator("b")).toHaveCount(0);
  await benPage.getByLabel("Message Lobby").fill("in 5");
  await benPage.getByRole("button", { name: "Send message" }).click();
  await expect(anaPage.getByRole("log")).toContainText("in 5");

  // Ana edits her message; Ben sees the edit.
  await anaPage.getByRole("log").getByText("<b>anyone</b> up for a scrim?").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Edit" }).click();
  await anaPage.getByRole("textbox", { name: "Edit message" }).fill("anyone up for a scrim at 8?");
  await anaPage.getByRole("textbox", { name: "Edit message" }).press("Enter");
  await expect(log).toContainText("anyone up for a scrim at 8? (edited)");
  await shot(benPage, "21-voice-server");

  // Screen sharing: Ben shares, Ana watches it at no more than 1080p.
  await startSharing(benPage);
  const video = anaPage.getByLabel("Screen shares").locator("video");
  await expect(anaPage.getByLabel("Screen shares")).toContainText("ben's screen", { timeout: 20_000 });
  await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.videoWidth), { timeout: 20_000 }).toBeGreaterThan(0);
  await shot(anaPage, "22-voice-screen-share");
  const size = await video.evaluate((element: HTMLVideoElement) => ({ width: element.videoWidth, height: element.videoHeight }));
  expect(size.width).toBeLessThanOrEqual(1920);
  expect(size.height).toBeLessThanOrEqual(1080);
  await stopSharing(benPage);
  await expect(anaPage.getByLabel("Screen shares")).toHaveCount(0);

  // Messages and Voice are two modes: the voice bar stays in both, and leads back.
  await anaPage.keyboard.press("Control+1");
  await expect(anaPage.getByRole("button", { name: "Messages" })).toHaveAttribute("aria-current", "page");
  await expect(anaPage.getByRole("complementary", { name: "Conversations" })).toBeVisible();
  await expect(channels(anaPage)).toHaveCount(0);
  await expect(anaPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  await shot(anaPage, "24-voice-bar-in-messages");
  await anaPage.getByTitle("Open Friday Night Squad").click();
  await expect(channels(anaPage)).toBeVisible();
  await anaPage.keyboard.press("Control+1");
  await anaPage.keyboard.press("Control+2");
  await expect(anaPage.getByRole("log", { name: "Lobby text chat" })).toContainText("in 5");

  // Channel files: Ben uploads one from the channel's menu (the header has no
  // Files button), Ana finds it there too and downloads it, and only Ben may delete it.
  await expect(benPage.getByRole("button", { name: "Files in Lobby" })).toHaveCount(0);
  await channels(benPage).getByRole("button", { name: /^Lobby/ }).click({ button: "right" });
  await benPage.getByRole("menuitem", { name: "Files" }).click();
  const benFiles = benPage.getByRole("dialog", { name: "Files in Lobby" });
  await expect(benFiles).toContainText("No files here yet");
  await benFiles.getByLabel("Choose files to upload").setInputFiles({ name: "tuesday demo.txt", mimeType: "text/plain", buffer: Buffer.from("round 14 onwards\n".repeat(500)) });
  await expect(benFiles.getByRole("list", { name: "Files" })).toContainText("tuesday demo.txt");
  await expect(benFiles.getByRole("list", { name: "Files" })).toContainText("8.3 KB · ben");
  await expect(benPage.getByRole("status").filter({ hasText: "Uploaded tuesday demo.txt" })).toBeVisible();

  await channels(anaPage).getByRole("button", { name: /^Lobby/ }).click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Files" }).click();
  const anaFiles = anaPage.getByRole("dialog", { name: "Files in Lobby" });
  await expect(anaFiles.getByRole("button", { name: "Delete tuesday demo.txt" })).toHaveCount(0);
  const [download] = await Promise.all([
    anaPage.waitForEvent("download"),
    anaFiles.getByRole("button", { name: "Download tuesday demo.txt" }).click(),
  ]);
  expect(download.suggestedFilename()).toBe("tuesday demo.txt");
  expect(readFileSync(await download.path(), "utf8")).toBe("round 14 onwards\n".repeat(500));
  await expect(anaPage.getByRole("status").filter({ hasText: "Downloaded tuesday demo.txt" })).toBeVisible();
  await shot(anaPage, "26-voice-files");
  // Downloading does not leave the page, so her voice stays up.
  await expect(anaPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible();
  await talks(benPage, "ana", 10_000);

  // The open list follows the server: Ben deletes the file and it leaves Ana's.
  await benFiles.getByRole("button", { name: "Delete tuesday demo.txt" }).click();
  // Escape closes only the question on top, not the files under it.
  const deleteFile = benPage.getByRole("dialog", { name: "Delete file" });
  await expect(deleteFile.getByRole("button", { name: "Delete", exact: true })).toBeFocused();
  await benPage.keyboard.press("Escape");
  await expect(deleteFile).toHaveCount(0);
  await expect(benFiles).toBeVisible();
  await expect(benFiles.getByRole("button", { name: "Delete tuesday demo.txt" })).toBeFocused();
  await benFiles.getByRole("button", { name: "Delete tuesday demo.txt" }).click();
  await benPage.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(anaFiles).toContainText("No files here yet");
  await anaFiles.getByRole("button", { name: "Close", exact: true }).last().click();
  await benPage.keyboard.press("Escape");

  // Client info, as in TeamSpeak: ping, idle time, and Ben's own connection figures.
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  const info = anaPage.getByRole("dialog", { name: "Client info: ben" });
  const row = (label: string) => info.locator(".vinfo > div").filter({ has: anaPage.getByText(label, { exact: true }) }).locator("dd");
  await expect(row("Username")).toHaveText("ben");
  await expect(row("Channel")).toHaveText("Lobby");
  await expect(row("Ping")).toHaveText(/^\d+ ms$/);
  await expect(row("Idle for")).toHaveText(/^\d+s$/);
  await expect(row("Connected for")).toHaveText(/^\d+s$/);
  await expect(row("Bytes sent")).toHaveText(/^[\d.]+ (KB|MB)$/, { timeout: 10_000 });
  await expect(row("Bytes received")).toHaveText(/^[\d.]+ (KB|MB)$/);
  await expect(row("Bandwidth, last second")).toHaveText(/^[\d.]+ (B|KB)\/s sent · [\d.]+ (B|KB)\/s received$/);
  await expect(row("Packet loss")).toHaveText(/^[\d.]+% sent · [\d.]+% received$/);
  await expect(row("Voice codec")).toHaveText("Opus, up to 64 kbps");
  await shot(anaPage, "27-voice-client-info");
  await info.getByRole("button", { name: "Close" }).last().click();

  // Nobody is an admin yet, so there is nothing to manage with: Ana can't
  // hold Ben to move him, nor herself (she joins by double-clicking).
  await expect(person(anaPage, "ana")).not.toHaveAttribute("data-movable", "true");
  await expect(person(anaPage, "ben")).not.toHaveAttribute("data-movable", "true");
  await expect(anaPage.getByRole("button", { name: /^Create (text|voice) channel$/ })).toHaveCount(0);
  await person(anaPage, "ben").click();
  await expect(anaPage.getByRole("menuitem", { name: "View profile" })).toBeVisible();
  await expect(anaPage.getByRole("menuitem", { name: "Kick" })).toHaveCount(0);
  await anaPage.keyboard.press("Escape");

  // A privilege key makes Ana an admin.
  await anaPage.getByTitle("Switch server").click();
  await anaPage.getByRole("menuitem", { name: "Use privilege key" }).click();
  await anaPage.getByRole("textbox", { name: "Privilege key" }).fill("AAAAA-BBBBB-CCCCC-DDDDD");
  await anaPage.getByRole("button", { name: "Redeem" }).click();
  await expect(anaPage.getByRole("alert")).toContainText("wrong or was already used");
  await anaPage.getByRole("textbox", { name: "Privilege key" }).fill(privilegeKey);
  await anaPage.getByRole("button", { name: "Redeem" }).click();
  await expect(anaPage.getByText("You're an admin")).toBeVisible();

  // She creates a voice channel; Ben sees it and joins it by double-click.
  await anaPage.getByRole("button", { name: "Create voice channel" }).click();
  await expect(anaPage.getByRole("radio", { name: /^Voice/ })).toBeChecked();
  await anaPage.getByLabel("Channel name").fill("Raid night");
  await anaPage.getByRole("button", { name: "Create", exact: true }).click();
  const raid = channels(benPage).getByRole("button", { name: /^Raid night/ });
  await raid.dblclick();
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Raid night");
  await expect(benPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
  // Ben is no longer heard in the Lobby, and the Lobby's unread count shows him new text.
  await anaPage.getByLabel("Message Lobby").fill("where did you go");
  await anaPage.getByLabel("Message Lobby").press("Enter");
  await expect(channels(benPage).getByLabel("1 unread")).toBeVisible();

  // Ana moves him back from his menu, then drags him to Raid night and back.
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Move to my channel" }).click();
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  await expect(benPage.getByText("ana moved you to Lobby.")).toBeVisible();

  await person(anaPage, "ben").dragTo(channels(anaPage).getByRole("button", { name: /^Raid night/ }));
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Raid night");
  await person(anaPage, "ben").dragTo(channels(anaPage).getByRole("button", { name: /^Lobby/ }));
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  // As an admin she still can't hold herself; Ben she can.
  await expect(person(anaPage, "ana")).not.toHaveAttribute("data-movable", "true");
  await expect(person(anaPage, "ben")).toHaveAttribute("data-movable", "true");
  // Holding Ben dims his row and his name follows the pointer; the channel under it lights up.
  // Escape puts him back: he stays, and no menu opens.
  const benRow = person(anaPage, "ben");
  const from = (await benRow.boundingBox())!;
  const raidRow = (await channels(anaPage).getByRole("button", { name: /^Raid night/ }).boundingBox())!;
  await anaPage.mouse.move(from.x + 30, from.y + from.height / 2);
  await anaPage.mouse.down();
  await anaPage.mouse.move(raidRow.x + 40, raidRow.y + raidRow.height / 2, { steps: 6 });
  await expect(anaPage.locator(".vheld")).toContainText("ben");
  await expect(benRow).toHaveClass(/is-held/);
  await expect(channels(anaPage).locator(".channel.is-drop")).toContainText("Raid night");
  await shot(anaPage, "28-voice-holding-member");
  await anaPage.keyboard.press("Escape");
  await expect(anaPage.locator(".vheld")).toHaveCount(0);
  await anaPage.mouse.up();
  await expect(benRow).not.toHaveClass(/is-held/);
  await expect(anaPage.getByRole("menuitem")).toHaveCount(0);
  await anaPage.waitForTimeout(500);
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  // A plain click on him still opens his menu.
  await benRow.click();
  await expect(anaPage.getByRole("menuitem", { name: "Client info" })).toBeVisible();
  await anaPage.keyboard.press("Escape");
  await expect(benPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });

  // A change to the channel's voice quality reaches the people already in it.
  await channels(anaPage).getByRole("button", { name: /^Lobby/ }).click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Edit channel" }).click();
  await anaPage.getByLabel(/^Voice quality/).fill("96");
  await anaPage.getByRole("button", { name: "Save" }).click();
  // The header keeps to the topic: no codec or screen-share line.
  await expect(benPage.locator(".voice__channel-head")).not.toContainText("kbps");
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  await expect(anaPage.getByRole("dialog", { name: "Client info: ben" })).toContainText("Opus, up to 96 kbps", { timeout: 10_000 });
  await anaPage.keyboard.press("Escape");

  // She server-mutes him, then kicks him.

  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Server mute" }).click();
  await expect(person(anaPage, "ben")).toHaveAccessibleName("ben, muted by an admin");
  await expect(benPage.getByRole("button", { name: "Muted by an admin", exact: true })).toBeDisabled();

  await person(anaPage, "ben").click({ button: "right" });
  await shot(anaPage, "23-voice-member-menu");
  await anaPage.getByRole("menuitem", { name: "Kick" }).click();
  await anaPage.getByLabel("Reason (optional)").fill("afk");
  await anaPage.getByRole("button", { name: "Kick" }).click();
  const kicked = benPage.getByRole("region", { name: "Kicked" });
  await expect(kicked).toBeVisible();
  await expect(kicked.getByRole("status")).toHaveText("You were kicked from Friday Night Squad");
  await expect(kicked.locator(".vstate__quote")).toContainText("afk");
  await expect(benPage.getByRole("group", { name: "Voice" })).toHaveCount(0);
  await expect(person(anaPage, "ben")).toHaveCount(0);

  // The server is remembered, and the text is still there when Ben returns.
  // He is left on the Kicked card, with a way back in.
  await expect(benPage.getByRole("complementary", { name: "Voice server" })).toContainText("Disconnected · kicked");
  await shot(benPage, "25-voice-kicked");
  await kicked.getByRole("button", { name: "Connect again" }).click();
  await expect(benPage.getByRole("region", { name: "Friday Night Squad" })).toBeVisible();
  await expect(benPage.getByRole("log", { name: "Lobby text chat" })).toContainText("where did you go");

  // Disconnecting leaves the server and clears the voice bar.
  await disconnect(anaPage);
  await expect(anaPage.getByRole("group", { name: "Voice" })).toHaveCount(0);
  await expect(anaPage.getByText("Not connected")).toBeVisible();
  await expect(person(benPage, "ana")).toHaveCount(0);
});

test("voice settings: push to talk, hotkeys, the microphone test, sound packs and muting a stream", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);
  await connect(anaPage);
  await expect(anaPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
  await connect(benPage);
  await expect(benPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
  // Voice activation is the default: the fake microphone's beeps open it.
  await talks(benPage, "ana", 20_000);

  // Settings are one click away in Voice mode, in TeamSpeak's sections.
  const settings = await openSettings(anaPage);
  await expect(settings.getByRole("tab")).toHaveText([/Messages$/, /Voice audio$/, /Voice sounds$/, /Hotkeys$/, /Away$/, /Notifications$/, /Security$/]);
  await expect(settings.getByRole("tab", { name: "Voice audio" })).toHaveAttribute("aria-selected", "true");
  const release = settings.getByLabel(/^Voice activation release delay/);
  await expect(release).toHaveValue("500");
  await release.fill("300");
  await expect(release).toHaveValue("300");
  await expect.poll(() => anaPage.evaluate(() => JSON.parse(localStorage.getItem("invid.voice.prefs")!).voiceReleaseMs)).toBe(300);
  // Changing how the microphone is captured reopens it without leaving the channel.
  await expect(settings.getByRole("switch", { name: /Echo cancellation/ })).toBeChecked();
  await settings.getByText("Echo cancellation", { exact: true }).click();
  await expect(settings.getByRole("switch", { name: /Echo cancellation/ })).not.toBeChecked();
  await expect(settings.getByRole("switch", { name: /Remove background noise/ })).not.toBeChecked();
  await talks(benPage, "ana", 10_000);

  // The test shows the level against the activation marker, live.
  await settings.getByRole("button", { name: "Begin test" }).click();
  const meter = settings.getByRole("meter", { name: "Microphone level" });
  await expect(meter).toHaveAttribute("aria-valuetext", /^-?\d+ dB$/);
  await expect(settings.getByText("Transmitting: you should hear yourself")).toBeVisible({ timeout: 10_000 });
  await shot(anaPage, "28-voice-settings-capture");
  // With the level set above anything the microphone produces, nothing transmits:
  // not in the test, and not in the channel.
  await settings.getByLabel(/^Voice activation level/).fill("0");
  await expect(settings.getByText("Not transmitting")).toBeVisible({ timeout: 5_000 });
  await silent(benPage, "ana");
  await settings.getByLabel(/^Voice activation level/).fill("-45");
  await expect(settings.getByText("Transmitting: you should hear yourself")).toBeVisible();
  await silent(benPage, "ana");
  await settings.getByRole("button", { name: "Stop test" }).click();
  await talks(benPage, "ana", 10_000);

  // Background noise removal runs RNNoise in the microphone path, live, without leaving the channel.
  const warnings: string[] = [];
  anaPage.on("console", (message) => { if (message.type() === "warning" || message.type() === "error") warnings.push(message.text()); });
  await settings.getByText("Remove background noise", { exact: true }).click();
  await expect(settings.getByRole("switch", { name: /Remove background noise/ })).toBeChecked();
  await anaPage.waitForTimeout(3_000);
  expect(warnings.filter((text) => /rnnoise|noise/i.test(text))).toEqual([]);
  await talks(benPage, "ana", 10_000);
  await settings.getByText("Remove background noise", { exact: true }).click();
  await expect(settings.getByRole("switch", { name: /Remove background noise/ })).not.toBeChecked();

  // Push to talk: silent until a key is bound and held.
  await settings.getByRole("radio", { name: /Push to talk/ }).check();
  await expect(settings.getByText("Nobody will hear you until a push-to-talk key is set.")).toBeVisible();
  await silent(benPage, "ana");
  await settings.getByRole("button", { name: "Set a key in Hotkeys" }).click();
  await expect(settings.getByRole("tab", { name: "Hotkeys" })).toHaveAttribute("aria-selected", "true");
  await expect(settings.getByRole("tab", { name: "Hotkeys" })).toBeFocused();
  await settings.getByRole("button", { name: "Add hotkey" }).click();
  await settings.getByRole("button", { name: "Keys for Push to talk: Not set" }).click();
  await anaPage.keyboard.press("F8");
  await expect(settings.getByRole("button", { name: "Keys for Push to talk: F8" })).toBeVisible();
  await settings.getByRole("button", { name: "Add hotkey" }).click();
  await settings.getByLabel("Action for hotkey 2").selectOption({ label: "Mute or unmute microphone" });
  await settings.getByRole("button", { name: "Keys for Mute or unmute microphone: Not set" }).click();
  await anaPage.keyboard.press("Control+Shift+KeyM");
  await expect(settings.getByRole("button", { name: "Keys for Mute or unmute microphone: Ctrl + Shift + M" })).toBeVisible();
  await shot(anaPage, "29-voice-settings-hotkeys");
  await settings.getByRole("button", { name: "Done" }).click();

  await anaPage.keyboard.down("F8");
  await talks(benPage, "ana", 10_000);
  await talks(anaPage, "ana", 10_000);
  await anaPage.keyboard.up("F8");
  await silent(benPage, "ana");

  // The mute hotkey works from anywhere in the app, and typing does not set off a plain key.
  await anaPage.keyboard.press("Control+Shift+KeyM");
  await expect(person(benPage, "ana")).toHaveAccessibleName("ana, muted");
  await anaPage.keyboard.press("Control+Shift+KeyM");
  await expect(person(benPage, "ana")).not.toHaveAccessibleName(/muted/);

  // Sound packs: the built-in ones, and a folder of the person's own clips.
  await openSettings(anaPage, "Voice sounds");
  await expect(settings.getByLabel("Sound pack", { exact: true })).toHaveValue("tones");
  await expect(settings.getByRole("switch", { name: /Microphone muted/ })).toBeChecked();
  await expect(settings.getByRole("switch", { name: /Push-to-talk pressed/ })).not.toBeChecked();
  await settings.getByRole("button", { name: "Play: Microphone muted" }).click();
  const pack = join(mkdtempSync(join(dataDir, "pack-")), "Tournament pack");
  mkdirSync(pack);
  writeFileSync(join(pack, "mic_muted.wav"), Buffer.from("RIFF"));
  writeFileSync(join(pack, "User Joined.mp3"), Buffer.from("ID3"));
  writeFileSync(join(pack, "readme.txt"), "not a sound");
  await settings.getByLabel("Choose a sound pack folder").setInputFiles(pack);
  await expect(settings.getByLabel("Sound pack", { exact: true }).locator("option:checked")).toHaveText("Tournament pack");
  await shot(anaPage, "30-voice-settings-sounds");
  await settings.getByRole("button", { name: "Remove Tournament pack" }).click();
  await expect(settings.getByLabel("Sound pack", { exact: true })).toHaveValue("tones");
  // The Sounds section is longer than the dialog, and scrolls.
  expect(await settings.getByRole("tabpanel").evaluate((panel) => panel.scrollHeight > panel.clientHeight && getComputedStyle(panel).overflowY === "auto")).toBe(true);
  // Every event can be switched off at once, or every sound with the "No sounds" pack.
  // A few events are quiet by default, so the button starts by switching them all on.
  await settings.getByRole("button", { name: "Switch all on" }).click();
  await expect(settings.getByRole("switch", { name: /Push-to-talk pressed/ })).toBeChecked();
  await settings.getByRole("button", { name: "Switch all off" }).click();
  await expect(settings.getByRole("switch", { name: /Microphone muted/ })).not.toBeChecked();
  await expect(settings.getByRole("switch", { name: /Push-to-talk pressed/ })).not.toBeChecked();
  await settings.getByLabel("Sound pack", { exact: true }).selectOption({ label: "No sounds" });
  await expect(settings.getByRole("switch", { name: /Microphone muted/ })).toBeDisabled();
  await expect(settings.getByRole("button", { name: /^Switch all/ })).toBeDisabled();
  await expect(settings.getByRole("button", { name: "Play: Microphone muted" })).toHaveCount(0);
  await settings.getByRole("tabpanel").evaluate((panel) => { panel.scrollTop = 0; });
  await shot(anaPage, "33-voice-settings-sounds-off");
  await settings.getByLabel("Sound pack", { exact: true }).selectOption({ label: "Spoken (system voice)" });
  await settings.getByRole("tab", { name: "Voice audio" }).click();
  await settings.getByLabel(/^Voice volume/).fill("0.5");
  await expect(settings.getByText("Voice volume: 50%")).toBeVisible();
  await settings.getByRole("button", { name: "Play test sound" }).click();
  await shot(anaPage, "31-voice-settings-playback");
  // The choices are kept.
  await settings.getByRole("button", { name: "Done" }).click();
  await openSettings(anaPage);
  await expect(settings.getByRole("radio", { name: /Push to talk/ })).toBeChecked();
  await settings.getByRole("radio", { name: /Voice activation/ }).check();
  await settings.getByRole("button", { name: "Done" }).click();

  // A stream's sound can be muted by whoever is watching, for themselves.
  await startSharing(anaPage);
  await expect(benPage.getByLabel("Screen shares")).toContainText("ana's screen", { timeout: 20_000 });
  await benPage.getByRole("button", { name: "Mute ana's stream" }).click();
  await expect(benPage.getByRole("button", { name: "Unmute ana's stream" })).toHaveAttribute("aria-pressed", "true");
  await expect(benPage.getByLabel("Screen shares").locator("video")).toBeVisible();
  await shot(benPage, "32-voice-stream-muted");
  await benPage.getByRole("button", { name: "Unmute ana's stream" }).click();
  await expect(benPage.getByRole("button", { name: "Mute ana's stream" })).toHaveAttribute("aria-pressed", "false");
  await stopSharing(anaPage);

  // So can a person, and how loud they are.
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Mute for me" }).click();
  await person(anaPage, "ben").click({ button: "right" });
  await expect(anaPage.getByRole("menuitem", { name: "Unmute for me" })).toBeVisible();
  await anaPage.getByRole("menuitem", { name: "Volume" }).click();
  await anaPage.getByLabel(/^ben's volume/).fill("0.4");
  await expect(anaPage.getByText("ben's volume: 40%")).toBeVisible();
  await anaPage.getByRole("button", { name: "Done" }).click();
});

/** A PNG drawn pixel by pixel, for test pictures. */
function png(width: number, height: number, colour: (x: number, y: number) => [number, number, number, number]): Buffer {
  const rows = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) rows.set(colour(x, y), y * (width * 4 + 1) + 1 + x * 4);
  }
  const chunk = (type: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const length = Buffer.alloc(4);
    length.writeUInt32BE(data.length);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(body));
    return Buffer.concat([length, body, crc]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 6, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", header), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))]);
}
// A red and gold badge for the server's emoji, and a dusk gradient for a screenshot.
const EMOJI_PNG = png(32, 32, (x, y) => {
  const d = Math.hypot(x - 15.5, y - 15.5);
  return d > 15 ? [0, 0, 0, 0] : d > 11 ? [242, 32, 67, 255] : [255, 200, 60, 255];
});
const PNG = png(320, 180, (x, y) => [40 + Math.round(x / 2), 30 + Math.round(y / 3), 120 - Math.round(y / 3), 255]);
/** The configured server default for names without a role colour. */
const SERVER_NAME_COLOUR = "rgb(153, 170, 181)";

test("chat: custom emoji from the panel, shortcuts, uploads, typing, away, the server log and connection quality", async ({ browser }) => {
  test.setTimeout(120_000);
  // The operator adds an emoji and turns video uploads off in the web panel.
  const operator = await httpClient.newContext({ baseURL: panel });
  const setup = await operator.post("/api/setup", { data: { code: setupCode, password: "panel-password-1" } });
  if (!setup.ok()) expect((await operator.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  for (const emoji of (await (await operator.get("/api/emojis")).json()).emojis) await operator.delete(`/api/emojis/${emoji.id}`);
  const added = await operator.post("/api/emojis", { data: { name: "pog", data: EMOJI_PNG.toString("base64") } });
  expect(added.ok(), await added.text()).toBe(true);
  expect((await operator.post("/api/emojis", { data: { name: "nope", data: Buffer.from("<svg/>").toString("base64") } })).status()).toBe(400);
  expect((await operator.put("/api/settings", { data: { maxVideoMb: 0, nameColour: "#99aab5" } })).ok()).toBe(true);

  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);
  await connect(anaPage);
  await connect(benPage);
  await anaPage.getByRole("button", { name: /^Lobby/ }).first().click();
  await benPage.getByRole("button", { name: /^Lobby/ }).first().click();
  const anaBox = anaPage.getByRole("textbox", { name: "Message Lobby" });
  const benBox = benPage.getByRole("textbox", { name: "Message Lobby" });

  // Typing shows to the other person in their colour, and never to the typist.
  await benBox.pressSequentially("gg ", { delay: 30 });
  const anaTyping = anaPage.locator(".vtyping");
  await expect(anaTyping).toContainText("ben is typing…");
  const benColour = await anaTyping.locator("strong").evaluate((name) => getComputedStyle(name).color);
  expect(benColour).toBe(SERVER_NAME_COLOUR);
  await expect(benPage.locator(".vtyping")).toBeEmpty();

  // A shortcut being typed offers emoji, the server's own first.
  await benBox.pressSequentially(":po");
  const suggestions = benPage.getByRole("listbox", { name: "Emoji suggestions" });
  await expect(suggestions.getByRole("option").first()).toContainText(":pog:");
  await benBox.press("Enter");
  await expect(benBox).toHaveValue("gg :pog: ");
  await benBox.pressSequentially(":fire: well played");
  await shot(benPage, "34-voice-chat-typing");
  await benBox.press("Enter");

  // The message arrives with the picture and the emoji, and typing ends.
  const line = anaPage.locator(".line").filter({ hasText: "well played" });
  await expect(line.getByRole("img", { name: ":pog:" })).toBeVisible();
  await expect.poll(() => line.getByRole("img", { name: ":pog:" }).evaluate((image: HTMLImageElement) => image.complete && image.naturalWidth)).toBe(32);
  await expect(line).toContainText("🔥");
  await expect(anaTyping).toBeEmpty();
  // The server colour applies to both the sender and the recipient.
  expect(await line.locator(".line__meta strong").evaluate((name) => getComputedStyle(name).color)).toBe(benColour);
  await expect(benPage.locator(".line").filter({ hasText: "well played" }).locator(".line__meta strong")).toHaveCSS("color", SERVER_NAME_COLOUR);

  // The picker inserts the server's emoji too.
  await anaPage.getByRole("button", { name: "Emoji" }).click();
  await anaPage.getByRole("dialog", { name: "Emoji" }).getByRole("button", { name: ":pog:" }).click();
  await expect(anaBox).toHaveValue(":pog:");
  await anaBox.fill("");

  // An image goes up, then with the message; the other person sees it and opens it large.
  const files = anaPage.getByLabel("Choose images, videos or sounds");
  await files.setInputFiles({ name: "clutch.png", mimeType: "image/png", buffer: PNG });
  const tray = anaPage.getByRole("list", { name: "Attachments" });
  await expect(tray.locator("li.is-ready")).toHaveCount(1);
  await anaBox.fill("look at this");
  await anaBox.press("Enter");
  await expect(tray).toHaveCount(0);
  const picture = benPage.locator(".line").filter({ hasText: "look at this" }).getByRole("img", { name: "clutch.png" });
  await expect(picture).toBeVisible();
  await expect.poll(() => picture.evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(320);
  await benPage.getByRole("button", { name: "Open clutch.png" }).click();
  await expect(benPage.getByRole("dialog", { name: "clutch.png" })).toBeVisible();
  await shot(benPage, "38-voice-chat-image-open");
  await benPage.keyboard.press("Escape");
  await expect(benPage.getByRole("dialog", { name: "clutch.png" })).toHaveCount(0);

  // Video is off on this server, and a file that only claims to be an image is refused by the server.
  await files.setInputFiles({ name: "round.webm", mimeType: "video/webm", buffer: Buffer.from("1a45dfa3", "hex") });
  await expect(anaPage.getByText("This server does not take video uploads.")).toBeVisible();
  await files.setInputFiles({ name: "fake.png", mimeType: "image/png", buffer: Buffer.from("<script>alert(1)</script>") });
  await expect(anaPage.getByText("That file is not the kind it says it is.")).toBeVisible();
  await expect(tray).toHaveCount(0);

  // Away: Ana says so with a message; Ben sees it in the tree and the server log.
  await person(anaPage, "ana").click();
  await anaPage.getByRole("menuitem", { name: "Set away" }).click();
  await anaPage.getByLabel("Away message (optional)").fill("brb");
  await anaPage.getByRole("dialog").getByRole("button", { name: "Go away" }).click();
  await expect(person(benPage, "ana")).toHaveAttribute("aria-label", /^ana, away/);
  await expect(person(benPage, "ana")).toHaveAttribute("title", "Away: brb");
  const log = await openLog(benPage);
  await expect(log).toContainText("ana is away: brb");
  await person(anaPage, "ana").click();
  await anaPage.getByRole("menuitem", { name: "Come back" }).click();
  await expect(log).toContainText("ana is back");
  await expect(person(benPage, "ana")).not.toHaveAttribute("aria-label", /away/);

  // Everyone's connection shows as signal bars from their ping and packet loss.
  await expect(person(benPage, "ana").getByRole("img", { name: /^Connection good/ })).toBeVisible({ timeout: 20_000 });
  await shot(benPage, "35-voice-chat-log-and-signal");

  // Mute is remembered for the next time Ana connects (Ben is still muted by an admin from the first test).
  await anaPage.getByRole("button", { name: "Mute microphone" }).click();
  await expect(person(benPage, "ana")).toHaveAttribute("aria-label", /muted/);
  await disconnect(anaPage);
  await expect(person(benPage, "ana")).toHaveCount(0);
  await anaPage.reload();
  await anaPage.getByRole("button", { name: "Voice", exact: true }).click();
  await anaPage.getByRole("dialog", { name: "Sync your saved servers?" })
    .getByRole("button", { name: "Cancel" }).click();
  await anaPage.getByRole("region", { name: "Friday Night Squad" }).getByRole("button", { name: "Connect" }).click();
  await expect(person(benPage, "ana")).toHaveAttribute("aria-label", /muted/);
  await expect(anaPage.getByRole("button", { name: "Unmute microphone" })).toBeVisible();
  await anaPage.getByRole("button", { name: "Unmute microphone" }).click();
  await expect(person(benPage, "ana")).not.toHaveAttribute("aria-label", /muted/);

  // The panel's Emoji tab and upload limits, for the screenshots.
  if (process.env.SCREENSHOT_DIR) {
    const panelPage = await (await browser.newContext({ storageState: await operator.storageState() })).newPage();
    await panelPage.goto(panel);
    await panelPage.getByRole("tab", { name: "Emoji" }).or(panelPage.getByRole("button", { name: "Emoji" })).first().click();
    await expect(panelPage.getByText(":pog:")).toBeVisible();
    await shot(panelPage, "36-panel-emoji");
    await panelPage.getByRole("tab", { name: "Settings" }).or(panelPage.getByRole("button", { name: "Settings" })).first().click();
    await panelPage.getByText("Chat uploads").scrollIntoViewIfNeeded();
    await shot(panelPage, "37-panel-chat-uploads");
    await panelPage.context().close();
  }

  await operator.dispose();
  await anaPage.close();
  await benPage.close();
});

test("chat: reactions, replies, editing and deleting, a gallery of images, and the server log panel", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);
  await connect(anaPage);
  await connect(benPage);
  const anaBox = anaPage.getByRole("textbox", { name: "Message Lobby" });
  const benBox = benPage.getByRole("textbox", { name: "Message Lobby" });
  const anaChat = anaPage.getByRole("log", { name: "Lobby text chat" });
  const benChat = benPage.getByRole("log", { name: "Lobby text chat" });
  // A message by its own text, not a reply quoting it.
  const line = (chat: typeof anaChat, text: string) => chat.locator(".line").filter({ has: chat.page().locator(".line__text", { hasText: text }) }).last();

  await anaBox.fill("who's on tonight?");
  await anaBox.press("Enter");
  const question = line(benChat, "who's on tonight?");
  await expect(question).toBeVisible();

  // Reactions: one click from the hover bar, then the chip under the message.
  await question.hover();
  await question.getByRole("toolbar", { name: "Message actions" }).getByRole("button", { name: "React with :thumbsup:" }).click();
  const anaThumbs = line(anaChat, "who's on tonight?").getByRole("button", { name: /^:thumbsup:, / });
  await expect(anaThumbs).toHaveAccessibleName(":thumbsup:, 1 reaction");
  await expect(anaThumbs).toHaveAttribute("aria-pressed", "false");
  await expect(anaThumbs).toHaveAttribute("title", "ben reacted with :thumbsup:");
  await anaThumbs.click();
  await expect(question.getByRole("button", { name: ":thumbsup:, 2 reactions" })).toHaveAttribute("title", "You and ana reacted with :thumbsup:");
  await expect(anaThumbs).toHaveAttribute("aria-pressed", "true");
  await anaThumbs.click();
  await expect(question.getByRole("button", { name: ":thumbsup:, 1 reaction" })).toBeVisible();
  // Any emoji from the picker.
  await question.hover();
  await question.getByRole("toolbar", { name: "Message actions" }).getByRole("button", { name: "Add reaction" }).click();
  const picker = benPage.getByRole("dialog", { name: "Add reaction" });
  await picker.getByLabel("Find emoji").fill("fire");
  await picker.getByRole("button", { name: ":fire:" }).click();
  await expect(picker).toHaveCount(0);
  await expect(line(anaChat, "who's on tonight?").getByRole("button", { name: ":fire:, 1 reaction" })).toBeVisible();

  // Replying: the answer shows what it answers, and stands out for the person answered.
  await question.hover();
  await question.getByRole("toolbar", { name: "Message actions" }).getByRole("button", { name: "Reply" }).click();
  await expect(benPage.getByRole("status").filter({ hasText: "Replying to ana" })).toBeVisible();
  await benBox.fill("me, from 9");
  await benBox.press("Enter");
  await expect(benPage.getByRole("status").filter({ hasText: "Replying to" })).toHaveCount(0);
  const answer = line(anaChat, "me, from 9");
  await expect(answer.getByRole("button", { name: "Replying to ana: who's on tonight?" })).toBeVisible();
  await expect(answer).toHaveClass(/is-for-me/);
  await expect(line(benChat, "me, from 9")).not.toHaveClass(/is-for-me/);
  await answer.getByRole("button", { name: /^Replying to ana/ }).click();
  await expect(line(anaChat, "who's on tonight?")).toHaveClass(/is-flash/);
  await shot(anaPage, "39-voice-chat-reactions-and-reply");

  // Editing in place: up in an empty box takes your last message; the reply follows the edit.
  await anaBox.focus();
  await anaBox.press("ArrowUp");
  const editor = anaChat.getByRole("textbox", { name: "Edit message" });
  await expect(editor).toHaveValue("who's on tonight?");
  await editor.fill("who's on tonight? starting at 9");
  await editor.press("Enter");
  await expect(editor).toHaveCount(0);
  await expect(line(benChat, "starting at 9")).toContainText("(edited)");
  await expect(line(benChat, "me, from 9").getByRole("button", { name: "Replying to ana: who's on tonight? starting at 9" })).toBeVisible();
  // Escape leaves an edit unsaved.
  await line(anaChat, "starting at 9").hover();
  await line(anaChat, "starting at 9").getByRole("button", { name: "Edit", exact: true }).click();
  await editor.fill("never mind");
  await editor.press("Escape");
  await expect(line(benChat, "starting at 9")).toBeVisible();

  // Keyboard: a line takes focus and shows its actions, Tab goes into it, and
  // the context-menu key opens its menu.
  const asked = line(benChat, "starting at 9");
  await benBox.focus();
  await benPage.keyboard.press("Tab");
  await asked.focus();
  await expect(asked.getByRole("toolbar", { name: "Message actions" })).toBeVisible();
  await benPage.keyboard.press("Tab");
  expect(await asked.evaluate((element) => element !== document.activeElement && element.contains(document.activeElement))).toBe(true);
  await expect(asked.getByRole("toolbar", { name: "Message actions" })).toBeVisible();
  await asked.focus();
  await benPage.keyboard.press("Shift+F10");
  await expect(benPage.getByRole("menuitem", { name: "Reply" })).toBeVisible();
  await benPage.keyboard.press("Escape");
  await expect(benPage.getByRole("menu")).toHaveCount(0);
  await expect(asked).toBeFocused();

  // Deleting: Shift skips the question; otherwise it asks.
  await anaBox.fill("oops wrong channel");
  await anaBox.press("Enter");
  const oops = line(anaChat, "oops wrong channel");
  await oops.hover();
  // The toolbar holds the quick reactions, the picker, Reply and Edit; More has the rest.
  const tools = await oops.getByRole("toolbar", { name: "Message actions" }).getByRole("button").evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label")));
  expect(tools.slice(0, 3).every((label) => label?.startsWith("React with"))).toBe(true);
  expect(tools.slice(3)).toEqual(["Add reaction", "Reply", "Edit", "More"]);
  await expect(oops.getByRole("button", { name: "Delete", exact: true })).toHaveCount(0);
  await oops.getByRole("button", { name: "More" }).click();
  await expect(anaPage.getByRole("menuitem", { name: "Reply" })).toHaveCount(0);
  await anaPage.getByRole("menuitem", { name: "Delete message" }).click({ modifiers: ["Shift"] });
  await expect(benChat).not.toContainText("oops wrong channel");
  const mine = line(benChat, "me, from 9");
  await mine.hover();
  await mine.getByRole("button", { name: "More" }).click();
  await benPage.getByRole("menuitem", { name: "Delete message" }).click();
  await benPage.getByRole("dialog", { name: "Delete message" }).getByRole("button", { name: "Delete" }).click();
  await expect(anaChat).not.toContainText("me, from 9");
  // Deleting the original shows on replies to it.
  await benBox.fill("count me in");
  await benBox.focus();
  await line(benChat, "starting at 9").hover();
  await line(benChat, "starting at 9").getByRole("button", { name: "Reply" }).click();
  await benBox.press("Enter");
  await line(anaChat, "starting at 9").hover();
  await line(anaChat, "starting at 9").getByRole("button", { name: "More" }).click();
  await anaPage.getByRole("menuitem", { name: "Delete message" }).click({ modifiers: ["Shift"] });
  await expect(line(benChat, "count me in").getByRole("button", { name: "Replying to a deleted message" })).toBeVisible();

  // Several images go together, and the viewer pages through them.
  const colours: [number, number, number][] = [[242, 32, 67], [60, 140, 240], [62, 194, 122]];
  await anaPage.getByLabel("Choose images, videos or sounds").setInputFiles(colours.map((colour, index) => ({
    name: `round ${index + 1}.png`,
    mimeType: "image/png",
    buffer: png(240, 160, (x, y) => [Math.round(colour[0] * (0.6 + x / 600)), Math.round(colour[1] * (0.6 + y / 400)), colour[2], 255]),
  })));
  await expect(anaPage.getByRole("list", { name: "Attachments" }).locator("li.is-ready")).toHaveCount(3);
  await anaBox.fill("final scores");
  await anaBox.press("Enter");
  const gallery = line(benChat, "final scores").getByRole("group", { name: "3 images" });
  await expect(gallery.getByRole("button")).toHaveCount(3);
  await shot(benPage, "40-voice-chat-gallery");
  await gallery.getByRole("button", { name: "Open round 2.png, image 2 of 3" }).click();
  const viewer = benPage.getByRole("dialog", { name: "round 2.png" });
  await expect(viewer).toContainText("2 of 3");
  await shot(benPage, "41-voice-chat-viewer");
  await benPage.keyboard.press("ArrowRight");
  await expect(benPage.getByRole("dialog", { name: "round 3.png" })).toContainText("3 of 3");
  await benPage.keyboard.press("ArrowRight");
  await expect(benPage.getByRole("dialog", { name: "round 1.png" })).toContainText("1 of 3");
  await benPage.getByRole("button", { name: "Previous image" }).click();
  await expect(benPage.getByRole("dialog", { name: "round 3.png" })).toBeVisible();
  await benPage.getByRole("tab", { name: "Image 2: round 2.png" }).click();
  await expect(benPage.getByRole("dialog", { name: "round 2.png" })).toBeVisible();
  await benPage.keyboard.press("Escape");
  await expect(benPage.getByRole("dialog")).toHaveCount(0);

  // The server log: a panel beside the chat, with filters and a count of what's new while it's closed.
  const panel = await openLog(benPage);
  await expect(panel).toContainText("Connected to Friday Night Squad");
  // The filters are checkable items in the options menu, which stays open as they change.
  const options = await logOptions(benPage);
  await options.getByRole("menuitemcheckbox", { name: "People" }).click();
  await expect(options.getByRole("menuitemcheckbox", { name: "People" })).toHaveAttribute("aria-checked", "false");
  await expect(panel).not.toContainText("Connected to Friday Night Squad");
  await expect(panel).toContainText("Showing Moves, Status, Files");
  await panel.getByRole("button", { name: "Show all" }).click();
  await expect(panel).toContainText("Connected to Friday Night Squad");
  await expect(panel.getByText(/^Showing /)).toHaveCount(0);
  // Clicking "Show all" closed the menu; its filters are all on again.
  const reopened = await logOptions(benPage);
  await expect(reopened.getByRole("menuitemcheckbox", { name: "People" })).toHaveAttribute("aria-checked", "true");
  await shot(benPage, "42-voice-server-log");
  await reopened.getByRole("menuitem", { name: "Clear the log" }).click();
  await expect(panel).toContainText("Nothing has happened since you connected.");
  await panel.getByRole("button", { name: "Close the server log" }).click();
  await expect(panel).toHaveCount(0);
  await person(anaPage, "ana").click();
  await anaPage.getByRole("menuitem", { name: "Set away" }).click();
  await anaPage.getByRole("dialog").getByRole("button", { name: "Go away" }).click();
  await expect(benPage.getByRole("button", { name: "More channel actions, 1 new in the server log" })).toBeVisible();
  await person(anaPage, "ana").click();
  await anaPage.getByRole("menuitem", { name: "Come back" }).click();
  await expect(benPage.getByRole("button", { name: "More channel actions, 2 new in the server log" })).toBeVisible();
  await (await channelActions(benPage)).getByRole("menuitem", { name: "Server log, 2 new" }).click();
  await expect(panel.locator(".vlogline")).toHaveText([/ana is away/, /ana is back/]);
  await expect(benPage.getByRole("button", { name: "More channel actions", exact: true })).toBeVisible();
  // Muting the feed stops new entries and the count until it is unmuted.
  await (await logOptions(benPage)).getByRole("menuitem", { name: "Mute the feed" }).click();
  await expect(panel.getByRole("img", { name: "Muted" })).toBeVisible();
  await panel.getByRole("button", { name: "Close the server log" }).click();
  await person(anaPage, "ana").click();
  await anaPage.getByRole("menuitem", { name: "Set away" }).click();
  await anaPage.getByRole("dialog").getByRole("button", { name: "Go away" }).click();
  await expect(person(benPage, "ana")).toHaveAttribute("aria-label", /away/);
  await expect(benPage.getByRole("button", { name: "More channel actions", exact: true })).toBeVisible();
  await openLog(benPage);
  await expect(panel.locator(".vlogline")).toHaveCount(2);
  await (await logOptions(benPage)).getByRole("menuitem", { name: "Unmute the feed" }).click();
  await expect(panel.getByRole("img", { name: "Muted" })).toHaveCount(0);

  await anaPage.close();
  await benPage.close();
});

test("text channels: listed on their own, chat only, nobody joins or is dragged in, and unread shows", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);
  await connect(anaPage);
  await connect(benPage);
  await expect(benPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
  // Ben is not an admin, so he has nothing to create channels with.
  await expect(benPage.getByRole("button", { name: /^Create (text|voice) channel$/ })).toHaveCount(0);

  // Ana, an admin since the first test, creates one from the Text channels section.
  // The name takes the focus each time the dialog opens, not just the first.
  const create = anaPage.getByRole("dialog", { name: "Create channel" });
  await channels(anaPage).getByRole("button", { name: "Create voice channel" }).click();
  await expect(create.getByLabel("Channel name")).toBeFocused();
  await anaPage.keyboard.press("Escape");
  await expect(create).toHaveCount(0);
  await channels(anaPage).getByRole("button", { name: "Create text channel" }).click();
  await expect(create.getByLabel("Channel name")).toBeFocused();
  await expect(create.getByRole("radio", { name: /^Text/ })).toBeChecked();
  // Voice settings only show for a voice channel.
  await expect(create.getByLabel(/^Voice quality/)).toHaveCount(0);
  await create.getByRole("radio", { name: /^Voice/ }).check();
  await expect(create.getByLabel(/^Voice quality/)).toBeVisible();
  await create.getByRole("radio", { name: /^Text/ }).check();
  await create.getByLabel("Channel name").fill("general");
  await create.getByLabel("Topic").fill("Anything goes");
  await shot(anaPage, "43-voice-create-text-channel");
  await create.getByRole("button", { name: "Create", exact: true }).click();

  // Both see it under Text channels, above the voice channels.
  for (const page of [anaPage, benPage]) {
    await expect(channels(page).getByRole("button", { name: /^general/ })).toBeVisible();
    expect(await channels(page).innerText()).toMatch(/text channels[\s\S]*general[\s\S]*voice channels[\s\S]*lobby/i);
  }

  // Ana is shown the new channel: a # header with its topic, and nothing about voice,
  // while her voice stays in the Lobby.
  const anaChat = anaPage.getByRole("log", { name: "general text chat" });
  await expect(anaChat).toBeVisible();
  const anaHead = anaPage.locator(".voice__channel-head");
  await expect(anaHead).toContainText("general");
  await expect(anaHead).toContainText("Anything goes");
  await expect(anaHead).not.toContainText("kbps");
  await expect(anaPage.getByRole("button", { name: "Join voice" })).toHaveCount(0);
  await expect(anaPage.getByRole("button", { name: "Leave voice", exact: true })).toHaveCount(0);
  await expect(anaPage.getByRole("button", { name: "Files in general" })).toHaveCount(0);
  await expect(anaPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");

  // Chatting works there; Ben, looking at the Lobby, sees it as unread.
  await anaPage.getByRole("textbox", { name: "Message #general" }).fill("gg everyone");
  await anaPage.getByRole("textbox", { name: "Message #general" }).press("Enter");
  await expect(anaChat).toContainText("gg everyone");
  const benGeneral = channels(benPage).getByRole("button", { name: /^general/ });
  await expect(benGeneral.getByLabel("1 unread")).toBeVisible();
  await expect(benGeneral).toHaveClass(/is-unread/);
  await shot(benPage, "44-voice-text-channel-unread");

  // Double-clicking a text channel only shows it: there is no voice to join.
  await benGeneral.dblclick();
  await expect(benGeneral).toHaveAttribute("aria-current", "true");
  await expect(benGeneral.getByLabel(/unread/)).toHaveCount(0);
  await expect(benGeneral).not.toHaveClass(/is-unread/);
  await expect(benPage.getByRole("log", { name: "general text chat" })).toContainText("gg everyone");
  await expect(benPage.getByRole("button", { name: "Join voice" })).toHaveCount(0);
  await benPage.getByRole("textbox", { name: "Message #general" }).fill("wp");
  await benPage.getByRole("textbox", { name: "Message #general" }).press("Enter");
  await expect(benPage.getByRole("log", { name: "general text chat" })).toContainText("wp");
  // Unsent text stays with its channel while looking at another.
  await benPage.getByRole("textbox", { name: "Message #general" }).fill("half a thought");
  await channels(benPage).getByRole("button", { name: /^Lobby/ }).click();
  await expect(benPage.getByRole("textbox", { name: "Message Lobby" })).toHaveValue("");
  await channels(benPage).getByRole("button", { name: /^general/ }).click();
  await expect(benPage.getByRole("textbox", { name: "Message #general" })).toHaveValue("half a thought");
  await benPage.getByRole("textbox", { name: "Message #general" }).fill("");
  await expect(anaChat).toContainText("wp");
  // His voice stays where it was.
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  await shot(benPage, "45-voice-text-channel");

  // Nobody can be dragged into it: Ben stays in the Lobby.
  await person(anaPage, "ben").dragTo(channels(anaPage).getByRole("button", { name: /^general/ }));
  await anaPage.waitForTimeout(500);
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  await expect(channels(anaPage).locator(".channel.is-drop")).toHaveCount(0);
  await expect(person(anaPage, "ben")).toBeVisible();

  // Its menu has no Join, nor the default star a text channel can't take.
  await channels(anaPage).getByRole("button", { name: /^general/ }).click({ button: "right" });
  await expect(anaPage.getByRole("menuitem", { name: "Files" })).toBeVisible();
  await expect(anaPage.getByRole("menuitem", { name: "Join channel" })).toHaveCount(0);
  await expect(anaPage.getByRole("menuitem", { name: "Make default channel" })).toHaveCount(0);
  // Editing it shows no voice settings.
  await anaPage.getByRole("menuitem", { name: "Edit channel" }).click();
  const edit = anaPage.getByRole("dialog", { name: "Edit text channel" });
  await expect(edit.getByLabel("Channel name")).toHaveValue("general");
  await expect(edit.getByLabel(/^Voice quality/)).toHaveCount(0);
  await expect(edit.getByRole("switch", { name: /Screen sharing/ })).toHaveCount(0);
  await edit.getByRole("button", { name: "Cancel" }).click();

  // The panel lists it as a text channel.
  const operator = await httpClient.newContext({ baseURL: panel });
  expect((await operator.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  const listed = (await (await operator.get("/api/channels")).json()).channels as { name: string; kind: string }[];
  expect(listed.find((channel) => channel.name === "general")?.kind).toBe("text");
  expect(listed.find((channel) => channel.name === "Lobby")?.kind).toBe("voice");
  await operator.dispose();

  await anaPage.close();
  await benPage.close();
});

/** Every file under a folder, for looking through what the server keeps. */
function filesUnder(folder: string): string[] {
  return readdirSync(folder, { withFileTypes: true, recursive: true }).filter((entry) => entry.isFile()).map((entry) => join(entry.parentPath, entry.name));
}

/** The server's database, read beside the running server. */
function serverDb<T>(read: (db: DatabaseSync) => T): T {
  const db = new DatabaseSync(join(dataDir, "voice.db"), { readOnly: true });
  try {
    return read(db);
  } finally {
    db.close();
  }
}

test("end-to-end encryption: nothing readable at rest, security codes, encrypted voice, a newcomer waiting for keys, and the history device", async ({ browser }) => {
  test.setTimeout(240_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);
  await connect(anaPage);
  await connect(benPage);
  const anaBox = anaPage.getByRole("textbox", { name: "Message Lobby" });
  const anaChat = anaPage.getByRole("log", { name: "Lobby text chat" });
  const benChat = () => benPage.getByRole("log", { name: "Lobby text chat" });
  const line = (chat: ReturnType<typeof benChat>, text: string) => chat.locator(".line").filter({ has: chat.page().locator(".line__text", { hasText: text }) }).last();

  // Check the Rust engine’s negotiated state on both sides.
  for (const page of [anaPage, benPage]) {
    await expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
    await expect.poll(() => voiceSecured(page), { timeout: 20_000 }).toBe(true);
  }
  // (Ben is still muted by an admin from the first test, which heard both ways.)
  await talks(benPage, "ana", 20_000);

  // The channel header says so.
  await expect(anaPage.locator(".voice__channel-head").getByRole("img", { name: "End-to-end encrypted" })).toBeVisible();
  await expect(anaPage.getByRole("img", { name: "History on this server can be read by its operator" })).toHaveCount(0);

  // Text and a picture reach Ben, while the server only ever holds ciphertext.
  const secretPicture = png(64, 48, (x, y) => [x * 3, y * 5, 200, 255]);
  await anaPage.getByLabel("Choose images, videos or sounds").setInputFiles({ name: "secret plan.png", mimeType: "image/png", buffer: secretPicture });
  await expect(anaPage.getByRole("list", { name: "Attachments" }).locator("li.is-ready")).toHaveCount(1);
  await anaBox.fill("secret words");
  await anaBox.press("Enter");
  const secret = line(benChat(), "secret words");
  await expect(secret).toBeVisible();
  await expect.poll(() => secret.getByRole("img", { name: "secret plan.png" }).evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(64);
  expect(await secret.getByRole("img", { name: "secret plan.png" }).getAttribute("src")).toMatch(/^blob:/);
  await expect(secret.locator(".line__flag")).toHaveCount(0);
  const rows = serverDb((db) => db.prepare("SELECT * FROM messages").all() as Record<string, unknown>[]);
  expect(rows.length).toBeGreaterThan(0);
  expect(JSON.stringify(rows)).not.toContain("secret words");
  const newest = rows.at(-1)!;
  expect(newest.body).toBe("");
  expect(JSON.parse(String(newest.sealed))).toMatchObject({ epoch: expect.any(Number), iv: expect.any(String), ct: expect.any(String) });
  for (const file of filesUnder(dataDir)) {
    const content = readFileSync(file);
    expect(content.includes("secret words"), file).toBe(false);
    expect(content.includes(secretPicture.subarray(-64)), file).toBe(false);
  }
  // Channel files too: the server keeps a placeholder name and ciphertext.
  await channels(anaPage).getByRole("button", { name: /^Lobby/ }).click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Files" }).click();
  const files = anaPage.getByRole("dialog", { name: "Files in Lobby" });
  await files.getByLabel("Choose files to upload").setInputFiles({ name: "battle plan.txt", mimeType: "text/plain", buffer: Buffer.from("flank left at 9") });
  await expect(files.getByRole("list", { name: "Files" })).toContainText("battle plan.txt");
  expect(JSON.stringify(serverDb((db) => db.prepare("SELECT * FROM files").all()))).not.toContain("battle plan");
  for (const file of filesUnder(dataDir)) expect(readFileSync(file).includes("flank left"), file).toBe(false);
  await files.getByRole("button", { name: "Close", exact: true }).last().click();

  // Security codes: what Ana sees for Ben is what Ben sees for himself.
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  const benAsSeen = anaPage.getByRole("region", { name: "ben's security code" });
  await expect(benAsSeen.locator(".vcode__digits")).toHaveText(/^(\d{5}){12}$/);
  await expect(benAsSeen).toContainText("Compare this code with ben over a separate trusted channel before confirming.");
  await shot(anaPage, "46-voice-security-code");
  const seenByAna = await benAsSeen.locator(".vcode__digits").getAttribute("aria-label");
  await anaPage.keyboard.press("Escape");
  await person(benPage, "ben").click({ button: "right" });
  await benPage.getByRole("menuitem", { name: "Client info" }).click();
  const own = benPage.getByRole("region", { name: "Your security code" });
  await expect(own.locator(".vcode__digits")).toHaveText(/^(\d{5}){12}$/);
  expect(await own.locator(".vcode__digits").getAttribute("aria-label")).toBe(seenByAna);
  await benPage.keyboard.press("Escape");
  // Settings › Security shows the same code, and the devices on this server.
  const security = await openSettings(benPage, "Security");
  const ownInSettings = security.getByRole("region", { name: "Your security code" });
  await expect(ownInSettings.locator(".vcode__digits")).toHaveText(/^(\d{5}){12}$/);
  expect(await ownInSettings.locator(".vcode__digits").getAttribute("aria-label")).toBe(seenByAna);
  await expect(security.getByRole("region", { name: "Your devices on this server" }).locator(".vdevices > div")).toHaveCount(1);
  await expect(security.getByRole("region", { name: "Your devices on this server" }).getByText("This computer")).toBeVisible();
  await security.getByRole("button", { name: "Done" }).click();

  // A newcomer: Ben comes back on a new install while Ana is away. Nobody
  // online holds the keys, so the history waits; it opens once Ana is back.
  await disconnect(benPage);
  await anaBox.fill("while you were out");
  await anaBox.press("Enter");
  await expect(line(anaChat, "while you were out")).toBeVisible();
  await disconnect(anaPage);
  await benPage.close();
  const newBen = await openApp(browser, ben);
  await newDevice(newBen);
  await connect(newBen);
  const newBenChat = newBen.getByRole("log", { name: "Lobby text chat" });
  await expect(newBenChat.locator(".line__text--sealed", { hasText: "Waiting for a member to share the keys" }).first()).toBeVisible();
  await expect(newBenChat).not.toContainText("while you were out");
  await shot(newBen, "47-voice-waiting-for-keys");
  await anaPage.getByRole("region", { name: "Friday Night Squad" }).getByRole("button", { name: "Connect" }).click();
  // Ana's app sees Ben's new keys and says so, in the log and beside his name.
  await expect(person(anaPage, "ben")).toHaveAttribute("aria-label", /security keys changed/, { timeout: 20_000 });
  await expect(await openLog(anaPage)).toContainText("ben's security keys changed. Check their security code.");
  await shot(anaPage, "48-voice-keys-changed");
  await expect(line(newBenChat, "while you were out")).toBeVisible({ timeout: 60_000 });
  await expect(line(newBenChat, "secret words")).toBeVisible();
  await shot(newBen, "49-voice-keys-shared");
  // Opening the dialog must not implicitly approve a changed device.
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  await expect(benAsSeen.getByRole("alert").filter({ hasText: "security keys changed" })).toBeVisible();
  await anaPage.keyboard.press("Escape");
  await expect(person(anaPage, "ben")).toHaveAttribute("aria-label", /security keys changed/);
  await person(newBen, "ben").click({ button: "right" });
  await newBen.getByRole("menuitem", { name: "Client info" }).click();
  const replacement = newBen.getByRole("region", { name: "Your security code" }).locator(".vcode__digits");
  await expect(replacement).toHaveText(/^(\d{5}){12}$/);
  const changedCode = await replacement.getAttribute("aria-label");
  expect(changedCode).toBeTruthy();
  expect(changedCode).not.toBe(seenByAna);
  await newBen.keyboard.press("Escape");
  await person(anaPage, "ben").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  await expect(benAsSeen.locator(".vcode__digits")).toHaveAttribute("aria-label", changedCode!);
  await benAsSeen.getByRole("button", { name: "I compared the code and it matches" }).click();
  await expect(benAsSeen).toContainText("Security code verified");
  await anaPage.keyboard.press("Escape");
  await expect(person(anaPage, "ben")).not.toHaveAttribute("aria-label", /security keys changed/);

  // The operator lets newcomers read history straight away: the server gets
  // a history device, which everyone's apps share their keys with, and the
  // header says the operator could read text history.
  const operator = await httpClient.newContext({ baseURL: panel });
  const setup = await operator.post("/api/setup", { data: { code: setupCode, password: "panel-password-1" } });
  if (!setup.ok()) expect((await operator.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  expect((await operator.put("/api/settings", { data: { historyEscrow: true } })).ok()).toBe(true);
  const notice = anaPage.locator(".voice__channel-head").getByRole("img", { name: "History on this server can be read by its operator" });
  await expect(notice).toBeVisible();
  await expect(newBen.locator(".voice__channel-head").getByRole("img", { name: "History on this server can be read by its operator" })).toBeVisible();
  await shot(anaPage, "50-voice-history-notice");
  // Once the history device holds every epoch, Ana leaves.
  const shared = () => serverDb((db) => {
    const epochs = (db.prepare("SELECT COUNT(*) AS n FROM text_epochs").get() as { n: number }).n;
    const held = (db.prepare("SELECT COUNT(*) AS n FROM epoch_wraps WHERE device_id NOT IN (SELECT device_id FROM devices)").get() as { n: number }).n;
    return epochs > 0 && held === epochs;
  });
  await expect.poll(shared, { timeout: 20_000 }).toBe(true);
  await disconnect(anaPage);
  // Ben on yet another install reads the history with nobody else online.
  await newBen.close();
  const thirdBen = await openApp(browser, ben);
  await newDevice(thirdBen);
  await connect(thirdBen);
  const thirdChat = thirdBen.getByRole("log", { name: "Lobby text chat" });
  await expect(line(thirdChat, "secret words")).toBeVisible({ timeout: 20_000 });
  await expect(line(thirdChat, "while you were out")).toBeVisible();
  await expect(thirdChat.locator(".line__text--sealed")).toHaveCount(0);
  await shot(thirdBen, "51-voice-history-device");

  // Ben now has three devices on the server; he removes an old one from his own Client info.
  await person(thirdBen, "ben").click({ button: "right" });
  await thirdBen.getByRole("menuitem", { name: "Client info" }).click();
  const devices = thirdBen.getByRole("region", { name: "Your devices on this server" });
  await expect(devices.locator(".vdevices > div")).toHaveCount(3);
  await expect(devices.getByText("This computer")).toHaveCount(1);
  await expect(devices.locator(".vdevices > div").last()).toContainText("This computer");
  const oldest = await devices.locator(".vdevices > div").first().getAttribute("data-device");
  await shot(thirdBen, "52-voice-own-devices");
  await devices.getByRole("button", { name: "Remove" }).first().click();
  await thirdBen.getByRole("dialog", { name: "Remove device" }).getByRole("button", { name: "Remove" }).click();
  await expect(devices.locator(".vdevices > div")).toHaveCount(2);
  const left = serverDb((db) => db.prepare("SELECT device_id FROM devices WHERE user_id = ?").all(ben.id) as { device_id: string }[]);
  expect(left.map((row) => row.device_id)).not.toContain(oldest);
  expect(serverDb((db) => db.prepare("SELECT COUNT(*) AS n FROM epoch_wraps WHERE device_id = ?").get(oldest) as { n: number }).n).toBe(0);
  await thirdBen.keyboard.press("Escape");

  // Turned off, the notice goes.
  expect((await operator.put("/api/settings", { data: { historyEscrow: false } })).ok()).toBe(true);
  await expect(thirdBen.locator(".voice__channel-head").getByRole("img", { name: "History on this server can be read by its operator" })).toHaveCount(0);
  await operator.dispose();
  await anaPage.close();
  await thirdBen.close();
});
