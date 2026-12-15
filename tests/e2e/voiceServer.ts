import { attachEngine } from "./previewEngine";
// Shared scaffolding for specs that run the app against a real voice server
// (the invid-voice-server checkout beside this one, or INVID_VOICE_SERVER_DIR,
// with its invid-relay binary). Invid.au is mocked, including the voice
// pass, which is signed with a key the test server is told to trust.
//
// A spec calls, at its top level:
//
//   const server = voiceServer();           // registers beforeAll/afterAll
//   test.skip(!voiceServerAvailable, ...);
//   test.describe.configure({ mode: "serial" });
//   test.use(voiceTestOptions);
//
// and then `server.openApp(browser, user)` and `connect(page, server.address)`.
// Each spec gets its own server, data folder and ports.

import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { expect, test, type Browser, type BrowserContext, type Page, type Route } from "@playwright/test";

export const serverDir = resolve(process.env.INVID_VOICE_SERVER_DIR ?? join(import.meta.dirname, "..", "..", "..", "invid-voice-server"));
export const voiceServerAvailable = existsSync(join(serverDir, "src", "main.ts")) && existsSync(join(serverDir, "bin", process.platform === "win32" ? "invid-relay.exe" : "invid-relay"));

export interface TestUser {
  id: number;
  username: string;
}

export const voiceTestOptions = {
  viewport: { width: 1280, height: 800 },
  // The test server's certificate is self-signed.
  ignoreHTTPSErrors: true,
  launchOptions: {
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
    ignoreDefaultArgs: ["--hide-scrollbars"],
    // A beeping microphone and a screen to share, granted without a prompt.
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--auto-select-desktop-capture-source=Entire screen"],
  },
};

// The stand-in for Invid.au's signing key.
const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const jwk = publicKey.export({ format: "jwk" });
const kid = createHash("sha256").update(Buffer.from(jwk.x!, "base64url")).digest("hex").slice(0, 16);

export function voicePass(serverId: string, user: TestUser): string {
  const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const head = part({ alg: "EdDSA", typ: "JWT", kid });
  const body = part({ iss: "https://invid.au", aud: serverId, sub: String(user.id), name: user.username, avatar: null, iat: now, exp: now + 60, jti: randomUUID() });
  return `${head}.${body}.${sign(null, Buffer.from(`${head}.${body}`), privateKey).toString("base64url")}`;
}

export async function freePorts(count: number): Promise<number[]> {
  const servers = await Promise.all(Array.from({ length: count }, () => new Promise<ReturnType<typeof createServer>>((done) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => done(server));
  })));
  const ports = servers.map((server) => (server.address() as { port: number }).port);
  await Promise.all(servers.map((server) => new Promise((done) => server.close(done))));
  return ports;
}

export interface OpenAppOptions {
  /**
   * The browser profile to use, kept across tests as an install keeps its
   * encryption keys in IndexedDB. Defaults to one per user; give another
   * name for a second device of the same user.
   */
  profile?: string;
  /** Runs in the page before the app, after the session is set (page.addInitScript). */
  init?: () => void;
  /** Handles a mocked Invid.au request first; return true when it answered. */
  route?: (path: string, route: Route) => Promise<boolean> | boolean;
}

export interface VoiceServer {
  /** `127.0.0.1:port` of the client port. */
  readonly address: string;
  readonly panel: string;
  readonly privilegeKey: string;
  readonly setupCode: string;
  readonly dataDir: string;
  /** Voice passes handed out so far. */
  readonly passesIssued: number;
  /** Calls to Invid.au's `/unread-summary` so far, by every page. */
  readonly unreadSummaryCalls: number;
  /** Runs the server's command line on its data folder (only safe for commands that work while it runs). */
  cli(...args: string[]): string;
  restartOnCandidate(): Promise<void>;
  /** The app, signed in as `user` through a remembered session, on a mocked Invid.au. */
  openApp(browser: Browser, user: TestUser, options?: OpenAppOptions): Promise<Page>;
}

/** Starts a voice server for the spec that calls it (in beforeAll) and stops it after. */
export function voiceServer(settings: { name?: string; legacyPackage?: string; nativeCandidate?: string; independentPages?: boolean } = {}): VoiceServer {
  if (settings.legacyPackage && settings.nativeCandidate) throw Error("Use the 1.0.0 bridge before the native server");
  let native: string | undefined;
  let directory = settings.legacyPackage ? join(settings.legacyPackage, "app") : serverDir;
  const runtime = () => native ?? (settings.legacyPackage ? resolve(directory, "../node/bin/node") : process.execPath);
  const argumentsFor = (...args: string[]) => [...(native ? [] : ["src/main.ts"]), "--data", dataDir, ...args];
  let daemon: ChildProcess | undefined;
  let dataDir = "";
  let address = "";
  let privilegeKey = "";
  let panel = "";
  let setupCode = "";
  let passesIssued = 0;
  let unreadSummaryCalls = 0;
  const profiles = new Map<string, BrowserContext>();

  const cli = (...args: string[]) => {
    const run = spawnSync(runtime(), argumentsFor(...args), { cwd: directory, encoding: "utf8" });
    if (run.status !== 0) throw new Error(`voice server ${args.join(" ")}: ${run.stderr || run.stdout}`);
    return run.stdout.trim();
  };

  test.beforeAll(async () => {
    if (!voiceServerAvailable) return;
    dataDir = mkdtempSync(join(tmpdir(), "invid-voice-e2e-"));
    const keys = join(dataDir, "keys.json");
    writeFileSync(keys, JSON.stringify({ keys: [{ kty: "OKP", crv: "Ed25519", x: jwk.x, kid }] }));
    const [clientPort, panelPort] = await freePorts(2);
    cli("set", "clientPort", String(clientPort));
    cli("set", "panelPort", String(panelPort));
    cli("set", "publicIp", "127.0.0.1");
    cli("set", "serverName", settings.name ?? "Friday Night Squad");
    privilegeKey = cli("privilege-key", "e2e");
    setupCode = cli("setup-code");
    panel = `http://127.0.0.1:${panelPort}`;
    address = `127.0.0.1:${clientPort}`;

    await start();
  });

  async function start() {
    daemon = spawn(runtime(), argumentsFor("--keys", join(dataDir, "keys.json")), { cwd: directory });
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
  }

  async function stop() {
    if (daemon && daemon.exitCode === null) {
      daemon.removeAllListeners("exit");
      const gone = new Promise((done) => daemon!.once("exit", done));
      daemon.kill("SIGTERM");
      await gone;
    }
  }

  if (settings.independentPages) {
    // Preserve each user’s IndexedDB but release every connection before the
    // next test. Otherwise an old peer can still occupy a channel or role.
    test.afterEach(async () => {
      for (const context of profiles.values()) {
        for (const page of context.pages()) {
          if (!page.isClosed()) await page.close();
        }
      }
    });
  }

  test.afterAll(async () => {
    await stop();
    if (dataDir) rmSync(dataDir, { recursive: true, force: true });
  });

  async function openApp(browser: Browser, user: TestUser, options: OpenAppOptions = {}): Promise<Page> {
    const key = options.profile ?? `user-${user.id}`;
    let context = profiles.get(key);
    if (!context) {
      const made = await browser.newContext();
      made.on("close", () => { if (profiles.get(key) === made) profiles.delete(key); });
      profiles.set(key, (context = made));
    }
    for (const open of context.pages()) await open.close();
    const page = await context.newPage();
    await attachEngine(page, Number(address.split(":")[1]), join(dataDir, "tls", "self-signed.crt"));
    // An error thrown in the app fails loudly in the test output.
    page.on("pageerror", (error) => console.error(`[${key}] page error: ${error.message}\n${error.stack ?? ""}`));
    await page.addInitScript((account) => {
      // Settings and saved servers start afresh in each test; the device's keys stay.
      if (!sessionStorage.getItem("e2e.started")) {
        sessionStorage.setItem("e2e.started", "1");
        localStorage.clear();
      }
      localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: account }));
      // Chromium's fake microphone beeps steadily; without these it fades out as background noise.
      if (!localStorage.getItem("invid.voice.prefs")) {
        localStorage.setItem("invid.voice.prefs", JSON.stringify({ noiseSuppression: false, autoGainControl: false }));
      }
    }, user);
    if (options.init) await page.addInitScript(options.init);
    await page.route("**/uploads/avatars/**", (route) => route.fulfill({ status: 404 }));
    await page.route("**/mobile/**", async (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname.replace("/mobile", "");
      if (options.route && (await options.route(path, route))) return;
      const json = (body: object) => route.fulfill({ json: body });
      if (path === "/auth/refresh") return json({ accessToken: "access", refreshToken: "refresh-2" });
      if (path === "/voice/pass") {
        expect(request.headers().authorization).toBe("Bearer access");
        const { serverId } = request.postDataJSON() as { serverId: string };
        passesIssued += 1;
        return json({ success: true, pass: voicePass(serverId, user), expiresIn: 60 });
      }
      if (path === "/unread-summary") {
        unreadSummaryCalls += 1;
        return json({ notificationsUnread: 0, messagesUnread: 0, total: 0 });
      }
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

  return {
    get address() { return address; },
    get panel() { return panel; },
    get privilegeKey() { return privilegeKey; },
    get setupCode() { return setupCode; },
    get dataDir() { return dataDir; },
    get passesIssued() { return passesIssued; },
    get unreadSummaryCalls() { return unreadSummaryCalls; },
    async restartOnCandidate() {
      if (native || (!settings.nativeCandidate && (!settings.legacyPackage || directory === serverDir))) {
        throw Error("Expected a pre-upgrade server");
      }
      await stop();
      native = settings.nativeCandidate && resolve(settings.nativeCandidate);
      directory = native ? dirname(native) : serverDir;
      await start();
    },
    cli,
    openApp,
  };
}

/** Voice mode, then a new server by address. */
export async function connect(page: Page, address: string, serverName = "Friday Night Squad") {
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await page.getByRole("button", { name: "Connect to a server", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("region", { name: serverName })).toBeVisible();
}

/** Saved only when SCREENSHOT_DIR is set, like the other workflows. */
export async function shot(page: Page, name: string) {
  if (!process.env.SCREENSHOT_DIR) return;
  await page.waitForTimeout(150);
  await page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/${name}.png` });
}

export const channels = (page: Page) => page.getByRole("navigation", { name: "Channels" });
export const person = (page: Page, name: string) => channels(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });

/** Makes `page`'s user an admin with the server's privilege key. */
export async function redeemAdmin(page: Page, key: string) {
  await page.getByTitle("Switch server").click();
  await page.getByRole("menuitem", { name: "Use privilege key" }).click();
  await page.getByRole("textbox", { name: "Privilege key" }).fill(key);
  await page.getByRole("button", { name: "Redeem" }).click();
  await expect(page.getByText("You're an admin")).toBeVisible();
}
