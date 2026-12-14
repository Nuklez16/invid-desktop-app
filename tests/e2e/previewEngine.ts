// Playwright-only IPC. Chromium still exercises application code, real identity
// protection, MLS and the pinned QUIC engine. No listener or production hook.
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { resolve } from "node:path";
import { mkdirSync, mkdtempSync } from "node:fs";
import type { BrowserContext, Page } from "@playwright/test";

// One device profile owns its Secret Service for the lifetime of the
// browser context. Reopening the window must not discard the wrapping key.
const keyrings = new WeakMap<BrowserContext, Promise<NodeJS.ProcessEnv>>();
function profileEnvironment(context: BrowserContext): Promise<NodeJS.ProcessEnv> {
  const profiles = process.env.INVID_TEST_PROFILES;
  if (!profiles) return Promise.resolve(process.env);
  const existing = keyrings.get(context);
  if (existing) return existing;
  const home = mkdtempSync(resolve(profiles, "client."));
  const env = { ...process.env, HOME: home, XDG_CONFIG_HOME: resolve(home, "config"),
    XDG_DATA_HOME: resolve(home, "data"), XDG_RUNTIME_DIR: resolve(home, "run") };
  mkdirSync(env.XDG_RUNTIME_DIR, { mode: 0o700 });
  const service = spawn("dbus-run-session", ["--", "bash", "scripts/preview-keyring.sh"],
    { env, stdio: ["pipe", "pipe", "inherit"] });
  let closing = false;
  context.once("close", () => {
    closing = true;
    service.stdin.end();
  });
  // Let the runner exit even when Chromium is terminated by the test worker.
  service.unref();
  const ready = new Promise<NodeJS.ProcessEnv>((resolve, reject) => {
    const lines = createInterface({ input: service.stdout });
    lines.once("line", address => {
      if (!address.startsWith("unix:")) return reject(new Error("Invalid private bus address"));
      resolve({ ...env, DBUS_SESSION_BUS_ADDRESS: address });
    });
    service.once("error", reject);
    service.once("exit", () => {
      if (closing) return;
      reject(new Error("Test profile keyring stopped"));
      console.error("Test profile keyring stopped unexpectedly");
      void context.close({ reason: "Test profile keyring stopped" }).catch(() => {});
    });
  });
  keyrings.set(context, ready);
  return ready;
}

let nextTone = 0;
const routes = new WeakMap<Page, (record: string) => string>();
const secured = new WeakMap<Page, boolean>();
export function voiceSecured(page: Page) {
  return secured.get(page) === true;
}
const disconnect = new WeakMap<Page, () => void>();

export function routeRecord(page: Page, route: (record: string) => string) {
  routes.set(page, route);
}

export function dropConnection(page: Page) {
  const drop = disconnect.get(page);
  if (!drop) throw Error("No active engine");
  drop();
}

export async function attachEngine(page: Page, port: number, certificate: string, opened?: () => void) {
  const environment = await profileEnvironment(page.context());
  const profile = process.env.INVID_PREVIEW_PROFILE === "release" ? "release" : "debug";
  const binary = resolve("src-tauri/engine/target", profile, "examples/preview" + (process.platform === "win32" ? ".exe" : ""));
  const frequency = 300 + (nextTone++ % 16) * 70;
  function launch() {
    const child = spawn(binary, [String(port), certificate], {
      stdio: ["pipe", "pipe", "inherit"],
      env: { ...environment, INVID_TEST_TONE_HZ: String(frequency) },
    });
    let sequence = 0;
    const pending = new Map<number, { resolve: (value: unknown) => void; reject: (err: Error) => void }>();
    let stopped = false;
    let rendering = false;
    function stop() {
      if (stopped) return;
      stopped = true;
      secured.delete(page);
      for (const promise of pending.values()) promise.reject(new Error("Preview engine closed"));
      pending.clear();
      if (child.exitCode === null && child.signalCode === null) {
        child.stdin.end();
        const timer = setTimeout(() => child.kill(), 1500);
        timer.unref();
        child.once("exit", () => clearTimeout(timer));
      }
    }
    let channel: number | undefined;
    disconnect.set(page, () => {
      if (!channel || stopped) throw Error("No active channel");
      stop();
      engine = undefined;
      void page.evaluate(id => (window as any).__previewEvent(id, null), channel);
    });
    child.once("exit", stop);
    child.once("error", stop);
    child.stdin.on("error", stop);
    const input = createInterface({ input: child.stdout });
    input.on("line", (line) => {
      if (stopped) return;
      const data = JSON.parse(line);
      if (data.tile !== undefined) {
        if (rendering) return;
        rendering = true;
        void page.evaluate((frame) => (window as any).__previewFrame?.(frame), data).catch(() => {}).finally(() => { rendering = false; });
        return;
      }
      if (data.channel !== undefined) {
        channel = data.channel;
        if (data.message === null) secured.delete(page);
        else if (typeof data.message === "string" && data.message.includes("native.")) {
          const event = JSON.parse(data.message);
          // Only the engine rotation tests consume these per-packet probes.
          // Sending each through Chromium's debugger can stall real UI actions.
          // Keep every production event, including speech and key transitions.
          if (event.event === "native.test.frame" || event.event === "native.test.onset") return;
          if (event.event === "native.secured") secured.set(page, event.active === true);
        }
        const route = routes.get(page);
        if (route && typeof data.message === "string") data.message = route(data.message);
        void page.evaluate(({ channel, message }) => {
          (window as any).__previewEvent(channel, message);
        }, data).catch(() => {});
        return;
      }
      const promise = pending.get(data.id);
      pending.delete(data.id);
      if (data.error) promise?.reject(new Error("Native test command failed"));
      else promise?.resolve(data.value);
    });
    return { child, pending, stop, next: () => ++sequence };
  }
  let engine: ReturnType<typeof launch> | undefined;
  function reset() {
    engine?.stop();
    engine = undefined;
  }
  page.once("close", reset);
  page.on("framenavigated", frame => {
    if (frame === page.mainFrame()) reset();
  });
  await page.exposeBinding("__previewCommand", ({ frame }, method, args) => {
    if (frame !== page.mainFrame() || new URL(frame.url()).origin !== "http://localhost:4173") throw Error("Invalid preview request");
    const { child, pending, next } = engine ??= launch();
    if (child.exitCode !== null || child.killed || pending.size >= 256) throw Error("Preview engine unavailable");
    if (method === "voice_native_open" || method === "voice_tunnel_close") secured.delete(page);
    if (method === "voice_native_open") opened?.();
    const id = next();
    const request = JSON.stringify({ id, method, args });
    if (Buffer.byteLength(request) >= 4 * 1024 * 1024) throw Error("Request too large");
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      child.stdin.write(request + "\n");
    });
  });
  await page.addInitScript(() => {
    if (location.origin !== "http://localhost:4173") return;
    const callbacks = new Map<number, { send: (message: unknown) => void; index: number }>();
    let next = 0;
    const view = window as any;
    const surfaces = new Map<number, HTMLVideoElement>();
    const canvases = new WeakMap<HTMLVideoElement, HTMLCanvasElement>();
    view.__previewFrame = ({ tile, width, height, pixels }: { tile: number; width: number; height: number; pixels: string }) => {
      const video = surfaces.get(tile);
      if (!video?.isConnected) return;
      let canvas = canvases.get(video);
      if (!canvas) {
        canvas = document.createElement("canvas");
        canvas.width = width;
        canvas.height = height;
        canvases.set(video, canvas);
        video.srcObject = canvas.captureStream(10);
      }
      const bytes = Uint8ClampedArray.from(atob(pixels), c => c.charCodeAt(0));
      canvas.getContext("2d")!.putImageData(new ImageData(bytes, width, height), 0, 0);
    };
    view.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: (_event: string, id: number) => callbacks.delete(id) };
    view.__previewEvent = (id: number, message: unknown) => {
      const callback = callbacks.get(id);
      if (callback) callback.send({ index: callback.index++, message });
    };
    const listeners = new Set<number>();
    let capture: string | undefined;
    view.__endCapture = async () => {
      if (!capture) throw Error("No capture to end");
      await view.__previewCommand("capture_stop", { port: view.__previewPort });
      view.__invidCapture?.stop(capture);
      for (const id of [...listeners]) callbacks.get(id)?.send({ payload: capture });
      capture = undefined;
    };
    view.__TAURI_INTERNALS__ = {
      transformCallback(send: (message: unknown) => void) {
        callbacks.set(++next, { send, index: 0 });
        return next;
      },
      unregisterCallback(id: number) { callbacks.delete(id); },
      async invoke(method: string, args: Record<string, any> = {}) {
        if (method === "plugin:event|listen" && args.event === "voice-capture-ended") {
          listeners.add(args.handler);
          return args.handler;
        }
        if (method === "plugin:event|unlisten") return void listeners.delete(args.eventId);
        if (method === "capture_sources") return view.__invidCapture.sources();
        if (method === "voice_video_codec") return view.__previewCommand(method, { port: view.__previewPort });
        if (method === "capture_start") {
          const result = await view.__previewCommand(method, args.native);
          capture = await view.__invidCapture?.start(args) ?? result.url;
          return { ...result, url: capture };
        }
        if (method === "capture_stop" && args.url === capture) {
          view.__invidCapture?.stop(capture);
          capture = undefined;
          return view.__previewCommand(method, { port: view.__previewPort });
        }
        if (method === "voice_native_open") view.__previewPort = args.port;
        if (method === "voice_native_surface") {
          if (!args.rect) surfaces.delete(args.user);
          else {
            const [x, y, w, h] = args.rect;
            const target = document.elementFromPoint((x+w/2)/devicePixelRatio, (y+h/2)/devicePixelRatio);
            if (target instanceof HTMLVideoElement) surfaces.set(args.user, target);
          }
        }
        const { events, ...rest } = args;
        return view.__previewCommand(method, { ...rest, channel: events?.id });
      },
    };
  });
}
