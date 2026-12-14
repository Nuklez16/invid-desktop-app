import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { shareBitrate, shareBox } from "./captureWire";
import type { ShareChoice, ShareInfo } from "./screenShare";
import { videoCodec } from "./videoCodec";
import { onLinux } from "../../app/platform.ts";

/** Only the picker selection and tile geometry cross IPC. */
export class NativeShare {
  private running?: { url: string; unlisten: () => void };
  private generation = 0;
  constructor(private readonly port: number, private readonly channelId: string) {}

  async start(choice: ShareChoice, ended: () => void): Promise<ShareInfo | null> {
    const { source, fps, audio, height } = choice;
    // Linux: the desktop's own picker asks what to share.
    if (!source && !onLinux) throw new Error("Choose a screen or window in the Invid picker.");
    const generation = ++this.generation;
    // A source can close while capture_start is still answering: remember
    // ended URLs until this share is in place, then check them.
    const endedEarly = new Set<string>();
    const unlisten = await listen<string>("voice-capture-ended", ({ payload }) => {
      if (this.running?.url !== payload) {
        if (generation === this.generation) endedEarly.add(payload);
        return;
      }
      this.running.unlisten();
      this.running = undefined;
      ended();
    });
    if (generation !== this.generation) {
      unlisten();
      return null;
    }
    const native = { port: this.port, channelId: this.channelId, bitrate: shareBitrate(height, fps) };
    const started = await invoke<{ url: string; audio: boolean; kind?: "screen" | "window" } | null>(
      "capture_start",
      source
        ? { ...shareBox(height), source: source.id, fps, audio, native }
        : { ...shareBox(height), fps, audio, soundFrom: choice.soundFrom ?? null, native },
    ).catch((failure) => {
      unlisten();
      throw failure;
    });
    // The desktop's picker was closed: whatever was shared goes on.
    if (!started) {
      unlisten();
      return null;
    }
    if (generation !== this.generation) {
      unlisten();
      await invoke("capture_stop", { url: started.url });
      return null;
    }
    if (endedEarly.has(started.url)) {
      unlisten();
      ended();
      return null;
    }
    this.running?.unlisten();
    this.running = { url: started.url, unlisten };
    if (source) return { name: source.name, kind: source.kind, fps, height, audio: started.audio };
    const kind = started.kind === "window" ? "window" : "screen";
    return { name: kind === "window" ? "A window" : "Your screen", kind, fps, height, audio: started.audio };
  }

  async stop(): Promise<void> {
    this.generation++;
    const previous = this.running;
    this.running = undefined;
    previous?.unlisten();
    if (previous) await invoke("capture_stop", { url: previous.url });
  }

  private readonly surfaces = new Set<() => void>();

  restore(): void {
    for (const refresh of this.surfaces) refresh();
  }

  attach(user: number, element: HTMLVideoElement): () => void {
    let last = "";
    // The tile says what it waits for, or what went wrong (stage.css).
    const tile = element.closest("figure") ?? element;
    let codec: "waiting" | "ready" | "failed" = "waiting";
    // Only Linux downloads a codec; elsewhere this resolves at once.
    if (onLinux) tile.setAttribute("data-status", "Getting the video codec…");
    videoCodec().then(
      () => {
        codec = "ready";
        tile.removeAttribute("data-status");
        refresh();
      },
      (failure: Error) => {
        codec = "failed";
        tile.setAttribute("data-status", failure.message);
      },
    );
    const show = (rect: number[] | null) => {
      if (codec !== "ready") return;
      const key = JSON.stringify(rect);
      if (last === key) return;
      last = key;
      void invoke("voice_native_surface", { port: this.port, user, rect }).catch(() => undefined);
    };
    const update = () => {
      const { left, top, width, height } = element.getBoundingClientRect();
      const visible = !document.hidden && width && height && document.elementFromPoint(left + width / 2, top + height / 2) === element;
      const caption = document.fullscreenElement === element ? 0 : (element.nextElementSibling?.getBoundingClientRect().height ?? 0) + 12;
      show(visible && height > caption
        ? [left, top, width, height - caption].map((n) => Math.round(n * devicePixelRatio))
        : null);
    };
    const refresh = () => {
      last = "";
      update();
    };
    this.surfaces.add(refresh);
    let density: MediaQueryList;
    const watchDensity = () => {
      density = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      density.addEventListener("change", watchDensity, { once: true });
      update();
    };
    watchDensity();
    const resize = new ResizeObserver(update);
    resize.observe(element);
    // Page changes come in bursts: measure at most once a frame.
    let frame = 0;
    const changes = new MutationObserver(() => {
      if (!frame) frame = requestAnimationFrame(() => {
        frame = 0;
        update();
      });
    });
    changes.observe(document.body, { childList: true, subtree: true });
    document.addEventListener("visibilitychange", update);
    document.addEventListener("fullscreenchange", update);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      this.surfaces.delete(refresh);
      density.removeEventListener("change", watchDensity);
      resize.disconnect();
      changes.disconnect();
      cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", update);
      document.removeEventListener("fullscreenchange", update);
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
      show(null);
    };
  }
}
