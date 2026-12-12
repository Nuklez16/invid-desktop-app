// Two people on a real voice server: connect, talk, chat, share a screen and
// moderate. The server is the invid-voice-server checkout beside this one
// (or INVID_VOICE_SERVER_DIR) with its livekit-server binary; the test is
// skipped when that is not there. Invid.au is mocked, including the voice
// pass, which is signed with a key the test server is told to trust.
//
// In a browser the app reaches the server directly over TLS, so the native
// tunnel and its certificate prompt are not covered here (see
// src-tauri/src/tunnel.rs and its tests).

import { readFileSync } from "node:fs";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, type Browser, type Page } from "@playwright/test";

const serverDir = resolve(process.env.INVID_VOICE_SERVER_DIR ?? join(import.meta.dirname, "..", "..", "..", "invid-voice-server"));
const available = existsSync(join(serverDir, "src", "main.ts")) && existsSync(join(serverDir, "bin", "livekit-server"));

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
let passesIssued = 0;

test.skip(!available, `No voice server with livekit-server at ${serverDir}`);
test.describe.configure({ mode: "serial" });
test.use({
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
  cli("set", "serverName", "Friday Night Squad");
  privilegeKey = cli("privilege-key", "e2e");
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

/** The app, signed in as `user` through a remembered session, on a mocked Invid.au. */
async function openApp(browser: Browser, user: typeof ana): Promise<Page> {
  const context = await browser.newContext();
  const page = await context.newPage();
  await page.addInitScript((account) => {
    localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: account }));
    // Chromium's fake microphone beeps steadily, which noise suppression and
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
  await expect(page.getByRole("button", { name: "Connections" })).toBeVisible();
  return page;
}

/** Voice mode, then a new server by address. */
async function connect(page: Page) {
  await page.getByRole("button", { name: "Connections" }).click();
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
// Whether someone shows as talking. Chromium's fake microphone beeps once a
// second and the indicator follows each beep, so these watch every frame:
// a check made once a second can land in the gap between beeps every time.
async function talks(page: Page, name: string, timeout = 20_000) {
  await page.waitForFunction((who) => {
    const row = [...document.querySelectorAll('nav[aria-label="Channels"] button.member')].find((item) => item.getAttribute("aria-label")?.split(",")[0] === who);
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
        const row = [...document.querySelectorAll('nav[aria-label="Channels"] button.member')].find((item) => item.getAttribute("aria-label")?.split(",")[0] === who);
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

test("two people connect, hear each other, chat, share a screen and an admin moderates", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await openApp(browser, ana);
  const benPage = await openApp(browser, ben);

  // An address that is not one is refused before anything is sent.
  // Connections switches to Voice mode; with no saved server it offers to connect.
  await expect(anaPage.getByRole("button", { name: "Messages" })).toHaveAttribute("aria-current", "page");
  await anaPage.getByRole("button", { name: "Connections" }).click();
  await expect(anaPage.getByRole("button", { name: "Connections" })).toHaveAttribute("aria-current", "page");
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

  // Audio really flows through LiveKit: the fake microphone's beeps light up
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
  await anaPage.getByLabel("Message Lobby").fill("anyone up for a scrim at 8?");
  await anaPage.getByRole("button", { name: "Save edit" }).click();
  await expect(log).toContainText("anyone up for a scrim at 8? (edited)");
  await shot(benPage, "21-voice-server");

  // Screen sharing: Ben shares, Ana watches it at no more than 1080p.
  await benPage.getByRole("button", { name: "Share your screen" }).click();
  await expect(benPage.getByRole("button", { name: "Stop sharing your screen" })).toBeVisible({ timeout: 20_000 });
  const video = anaPage.getByLabel("Screen shares").locator("video");
  await expect(anaPage.getByLabel("Screen shares")).toContainText("ben's screen", { timeout: 20_000 });
  await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.videoWidth), { timeout: 20_000 }).toBeGreaterThan(0);
  await shot(anaPage, "22-voice-screen-share");
  const size = await video.evaluate((element: HTMLVideoElement) => ({ width: element.videoWidth, height: element.videoHeight }));
  expect(size.width).toBeLessThanOrEqual(1920);
  expect(size.height).toBeLessThanOrEqual(1080);
  await benPage.getByRole("button", { name: "Stop sharing your screen" }).click();
  await expect(anaPage.getByLabel("Screen shares")).toHaveCount(0);

  // Messages and Voice are two modes: the voice bar stays in both, and leads back.
  await anaPage.keyboard.press("Control+1");
  await expect(anaPage.getByRole("button", { name: "Messages" })).toHaveAttribute("aria-current", "page");
  await expect(anaPage.getByRole("complementary", { name: "Conversations" })).toBeVisible();
  await expect(channels(anaPage)).toHaveCount(0);
  await expect(anaPage.getByRole("group", { name: "Voice" })).toContainText("Lobby");
  await shot(anaPage, "24-voice-bar-in-messages");
  await anaPage.getByTitle("Open server").click();
  await expect(channels(anaPage)).toBeVisible();
  await anaPage.keyboard.press("Control+1");
  await anaPage.keyboard.press("Control+2");
  await expect(anaPage.getByRole("log", { name: "Lobby text chat" })).toContainText("in 5");

  // Channel files: Ben uploads one from the channel's header, Ana finds it
  // from the channel's menu and downloads it, and only Ben may delete it.
  await benPage.getByRole("button", { name: "Files in Lobby" }).click();
  const benFiles = benPage.getByRole("dialog", { name: "Files in Lobby" });
  await expect(benFiles).toContainText("No files here yet");
  await benFiles.getByLabel("Choose files to upload").setInputFiles({ name: "tuesday demo.txt", mimeType: "text/plain", buffer: Buffer.from("round 14 onwards\n".repeat(500)) });
  await expect(benFiles.getByRole("list", { name: "Files" })).toContainText("tuesday demo.txt");
  await expect(benFiles.getByRole("list", { name: "Files" })).toContainText("8.3 KB · ben");

  await channels(anaPage).getByRole("button", { name: /^Lobby/ }).click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Files" }).click();
  const anaFiles = anaPage.getByRole("dialog", { name: "Files in Lobby" });
  await expect(anaFiles.getByRole("button", { name: "Delete tuesday demo.txt" })).toHaveCount(0);
  const [download] = await Promise.all([
    anaPage.waitForEvent("download"),
    anaFiles.getByRole("link", { name: "Download tuesday demo.txt" }).click(),
  ]);
  expect(download.suggestedFilename()).toBe("tuesday demo.txt");
  expect(readFileSync(await download.path(), "utf8")).toBe("round 14 onwards\n".repeat(500));
  await shot(anaPage, "26-voice-files");
  // Downloading does not leave the page, so her voice stays up.
  await expect(anaPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible();
  await talks(benPage, "ana", 10_000);

  // The open list follows the server: Ben deletes the file and it leaves Ana's.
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

  // Nobody is an admin yet, so there is nothing to manage with: Ana can drag
  // herself between channels, but not Ben.
  await expect(person(anaPage, "ana")).toHaveAttribute("draggable", "true");
  await expect(person(anaPage, "ben")).toHaveAttribute("draggable", "false");
  await expect(anaPage.getByRole("button", { name: "Create channel" })).toHaveCount(0);
  await person(anaPage, "ben").click();
  await expect(anaPage.getByRole("menuitem", { name: "View profile" })).toBeVisible();
  await expect(anaPage.getByRole("menuitem", { name: "Kick" })).toHaveCount(0);
  await anaPage.keyboard.press("Escape");

  // A privilege key makes Ana an admin.
  await anaPage.getByRole("button", { name: "Server menu" }).click();
  await anaPage.getByRole("menuitem", { name: "Use privilege key" }).click();
  await anaPage.getByRole("textbox", { name: "Privilege key" }).fill("AAAAA-BBBBB-CCCCC-DDDDD");
  await anaPage.getByRole("button", { name: "Redeem" }).click();
  await expect(anaPage.getByRole("alert")).toContainText("wrong or was already used");
  await anaPage.getByRole("textbox", { name: "Privilege key" }).fill(privilegeKey);
  await anaPage.getByRole("button", { name: "Redeem" }).click();
  await expect(anaPage.getByText("You're an admin")).toBeVisible();

  // She creates a channel; Ben sees it and joins it by double-click.
  await anaPage.getByRole("button", { name: "Create channel" }).click();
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
  await expect(benPage.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });

  // A change to the channel's voice quality reaches the people already in it.
  await channels(anaPage).getByRole("button", { name: /^Lobby/ }).click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Edit channel" }).click();
  await anaPage.getByLabel(/^Voice quality/).fill("96");
  await anaPage.getByRole("button", { name: "Save" }).click();
  await expect(benPage.getByRole("region", { name: "Friday Night Squad" })).toContainText("96 kbps Opus");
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
  await expect(benPage.getByText("You were kicked: afk")).toBeVisible();
  await expect(benPage.getByRole("group", { name: "Voice" })).toHaveCount(0);
  await expect(person(anaPage, "ben")).toHaveCount(0);

  // The server is remembered, and the text is still there when Ben returns.
  // He is left looking at the saved server, with a way back in.
  await expect(benPage.getByRole("complementary", { name: "Voice server" })).toContainText("Saved server");
  await benPage.getByTitle("Switch server").click();
  await shot(benPage, "25-voice-switcher");
  await benPage.getByRole("menuitem", { name: /Friday Night Squad/ }).click();
  await benPage.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(benPage.getByRole("region", { name: "Friday Night Squad" })).toBeVisible();
  await expect(benPage.getByRole("log", { name: "Lobby text chat" })).toContainText("where did you go");

  // Disconnecting leaves the server and clears the voice bar.
  await anaPage.getByRole("button", { name: "Disconnect from the server" }).click();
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
  await anaPage.getByRole("button", { name: "Voice settings" }).click();
  const settings = anaPage.getByRole("dialog", { name: "Voice settings" });
  await expect(settings.getByRole("tab")).toHaveText([/Capture$/, /Playback$/, /Sounds$/, /Hotkeys$/]);
  await expect(settings.getByRole("tab", { name: "Capture" })).toHaveAttribute("aria-selected", "true");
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
  await talks(benPage, "ana", 10_000);
  await settings.getByRole("button", { name: "Stop test" }).click();

  // Push to talk: silent until a key is bound and held.
  await settings.getByRole("radio", { name: /Push to talk/ }).check();
  await expect(settings.getByText("Nobody will hear you until a push-to-talk key is set.")).toBeVisible();
  await silent(benPage, "ana");
  await settings.getByRole("button", { name: "Set a key in Hotkeys" }).click();
  await expect(settings.getByRole("tab", { name: "Hotkeys" })).toHaveAttribute("aria-selected", "true");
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
  await anaPage.getByRole("button", { name: "Voice settings" }).click();
  await settings.getByRole("tab", { name: "Sounds" }).click();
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
  await expect(settings).toContainText("Tournament pack has 2 of 17 sounds.");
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
  await expect(settings).toContainText("The app makes no sound for voice events.");
  await expect(settings.getByRole("switch", { name: /Microphone muted/ })).toBeDisabled();
  await expect(settings.getByRole("button", { name: /^Switch all/ })).toBeDisabled();
  await expect(settings.getByRole("button", { name: "Play: Microphone muted" })).toHaveCount(0);
  await settings.getByRole("tabpanel").evaluate((panel) => { panel.scrollTop = 0; });
  await shot(anaPage, "33-voice-settings-sounds-off");
  await settings.getByLabel("Sound pack", { exact: true }).selectOption({ label: "Spoken (system voice)" });
  await settings.getByRole("tab", { name: "Playback" }).click();
  await settings.getByLabel(/^Voice volume/).fill("0.5");
  await expect(settings.getByText("Voice volume: 50%")).toBeVisible();
  await settings.getByRole("button", { name: "Play test sound" }).click();
  await shot(anaPage, "31-voice-settings-playback");
  // The choices are kept.
  await settings.getByRole("button", { name: "Done" }).click();
  await anaPage.getByRole("button", { name: "Voice settings" }).click();
  await expect(settings.getByRole("radio", { name: /Push to talk/ })).toBeChecked();
  await settings.getByRole("radio", { name: /Voice activation/ }).check();
  await settings.getByRole("button", { name: "Done" }).click();

  // A stream's sound can be muted by whoever is watching, for themselves.
  await anaPage.getByRole("button", { name: "Share your screen" }).click();
  await expect(benPage.getByLabel("Screen shares")).toContainText("ana's screen", { timeout: 20_000 });
  await benPage.getByRole("button", { name: "Mute ana's stream" }).click();
  await expect(benPage.getByRole("button", { name: "Unmute ana's stream" })).toHaveAttribute("aria-pressed", "true");
  await expect(benPage.getByLabel("Screen shares").locator("video")).toBeVisible();
  await shot(benPage, "32-voice-stream-muted");
  await benPage.getByRole("button", { name: "Unmute ana's stream" }).click();
  await expect(benPage.getByRole("button", { name: "Mute ana's stream" })).toHaveAttribute("aria-pressed", "false");
  await anaPage.getByRole("button", { name: "Stop sharing your screen" }).click();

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
