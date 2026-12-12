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
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
  await expect(person(anaPage, "ben")).toHaveAccessibleName(/talking/, { timeout: 20_000 });
  // Talking is measured in the app from the audio, so a person's own
  // indicator lights too, and it goes out promptly when the voice stops.
  await expect(person(anaPage, "ana")).toHaveAccessibleName(/talking/, { timeout: 20_000 });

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
  await expect(person(benPage, "ana")).toHaveAccessibleName(/talking/, { timeout: 10_000 });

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
