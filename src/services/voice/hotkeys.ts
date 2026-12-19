// Keys bound to voice actions: push-to-talk, mute, deafen, switching
// microphone. In the desktop app they are registered with the system, so
// they work while a game has the focus; in a browser (and where that
// registration fails) they work while the window has the focus.
//
// A system-wide hotkey is taken from other apps for as long as it is
// registered, so they are registered only while connected to a server.
//
// On Linux, X11 takes them through the same plugin. A Wayland session takes
// them through the desktop's GlobalShortcuts portal (src-tauri's
// portal_shortcuts.rs), where the desktop may ask the person to confirm each
// one, and may set another trigger; without that portal they work while the
// window has the focus.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { onLinux } from "../../app/platform.ts";
import type { Hotkey } from "./prefs";

export interface HotkeyAction {
  id: string;
  label: string;
  /** Acts for as long as the key is held, rather than once per press. */
  hold?: boolean;
}

export const HOTKEY_ACTIONS: HotkeyAction[] = [
  { id: "ptt", label: "Push to talk", hold: true },
  { id: "push_mute", label: "Push to mute", hold: true },
  { id: "toggle_mute", label: "Mute or unmute microphone" },
  { id: "toggle_deafen", label: "Deafen or undeafen" },
  { id: "next_input", label: "Switch to the next microphone" },
  { id: "next_output", label: "Switch to the next speakers" },
  { id: "toggle_transmit", label: "Switch between voice activation and push to talk" },
  { id: "toggle_streams", label: "Mute or unmute screen share sound" },
  { id: "volume_up", label: "Volume up" },
  { id: "volume_down", label: "Volume down" },
  { id: "toggle_share", label: "Open screen share, or stop sharing" },
  { id: "toggle_away", label: "Go away or come back" },
  { id: "disconnect", label: "Disconnect from the server" },
];

const MODIFIER_CODES = /^(Control|Alt|Shift|Meta|OS)(Left|Right)$/;

/** The combination a key press stands for, or "" while only modifiers are down. */
export function keysOf(event: KeyboardEvent): string {
  if (!event.code || MODIFIER_CODES.test(event.code)) return "";
  const parts: string[] = [];
  if (event.ctrlKey) parts.push("Control");
  if (event.altKey) parts.push("Alt");
  if (event.shiftKey) parts.push("Shift");
  if (event.metaKey) parts.push("Super");
  parts.push(event.code);
  return parts.join("+");
}

/** "Control+Shift+KeyM" as a person reads it: "Ctrl + Shift + M". */
export function keysLabel(keys: string): string {
  if (!keys) return "Not set";
  return keys.split("+").map((part) => {
    if (part === "CapsLock") return "Caps Lock";
    if (part === "ScrollLock") return "Scroll Lock";
    if (part === "NumLock") return "Num Lock";
    if (part === "Control") return "Ctrl";
    if (part === "Super") return "Win";
    return part
      .replace(/^Key(?=[A-Z]$)/, "")
      .replace(/^Digit(?=\d$)/, "")
      .replace(/^Numpad/, "Num ")
      .replace(/^Arrow/, "")
      .replace("Backquote", "`");
  }).join(" + ");
}

/** Whether a combination has no modifier, so typing that key would set it off. */
export const isBareKey = (keys: string) => Boolean(keys) && !keys.includes("+") && !/^F\d{1,2}$/.test(keys);

type Handler = (action: string, down: boolean) => void;

interface GlobalShortcuts {
  register(shortcut: string, handler: (event: { state: "Pressed" | "Released" }) => void): Promise<void>;
  unregister(shortcut: string): Promise<void>;
}

export class Hotkeys {
  private bound: Hotkey[] = [];
  /** Combinations registered with the system. */
  private readonly global = new Set<string>();
  private readonly held = new Set<string>();
  private listening = false;
  private generation = 0;
  /** Combinations the system refused, usually because another app holds them. */
  failed: string[] = [];
  /** Why no key could be system-wide (no hotkey portal on this desktop), or null. */
  note: string | null = null;
  /** What the desktop says triggers each combination, where it says (the portal). */
  triggers: Record<string, string> = {};
  /** Whether the keys are bound through the portal, and its events' listener. */
  private portal = false;
  private unlistenPortal?: () => void;

  private readonly handler: Handler;

  constructor(handler: Handler) {
    this.handler = handler;
  }

  /** Binds and releases run one after another, so two never interleave. */
  private queue: Promise<void> = Promise.resolve();

  /**
   * Binds `hotkeys`, replacing whatever was bound. `system` asks for
   * system-wide keys. Calls are serialised: a bind that is overtaken by a
   * newer one before it starts does nothing, so only the newest takes effect.
   */
  bind(hotkeys: Hotkey[], system: boolean): Promise<void> {
    const generation = ++this.generation;
    const run = this.queue.then(() => this.bindNow(generation, hotkeys, system));
    this.queue = run.catch(() => undefined);
    return run;
  }

  private async bindNow(generation: number, hotkeys: Hotkey[], system: boolean): Promise<void> {
    if (generation !== this.generation) return;
    await this.release();
    if (generation !== this.generation) return;
    this.bound = hotkeys.filter((hotkey) => typeof hotkey?.keys === "string" && hotkey.keys);
    this.failed = [];
    this.note = null;
    this.triggers = {};
    if (this.bound.length === 0) return;
    // Linux in a Wayland session: the portal, or the window's focus. Elsewhere `false`.
    const handled = system && isTauri() && onLinux && (await this.bindPortal(generation));
    if (system && isTauri() && !handled) {
      const api = await import("@tauri-apps/plugin-global-shortcut").catch(() => null) as GlobalShortcuts | null;
      for (const keys of new Set(this.bound.map((hotkey) => hotkey.keys))) {
        // Overtaken: the next bind in the queue releases what this one registered.
        if (generation !== this.generation) return;
        try {
          if (!api) throw new Error("unavailable");
          await api.register(keys, (event) => this.fire(keys, event.state === "Pressed"));
          this.global.add(keys);
        } catch {
          this.failed.push(keys);
        }
      }
    }
    // Whatever the system does not handle is caught while the window has the focus.
    if (this.bound.some((hotkey) => !this.global.has(hotkey.keys))) {
      document.addEventListener("keydown", this.onKeyDown, true);
      document.addEventListener("keyup", this.onKeyUp, true);
      window.addEventListener("blur", this.onBlur);
      this.listening = true;
    }
  }

  /**
   * Binds through the GlobalShortcuts portal. False outside Wayland, where the
   * plugin's X11 grab works; true once bound, or once the portal turned out
   * to be missing, leaving the keys to the window's focus.
   */
  private async bindPortal(generation: number): Promise<boolean> {
    const combinations = [...new Set(this.bound.map((hotkey) => hotkey.keys))];
    const label = (keys: string) =>
      this.bound.filter((hotkey) => hotkey.keys === keys).map((hotkey) => HOTKEY_ACTIONS.find((action) => action.id === hotkey.action)?.label ?? hotkey.action).join(", ");
    let bound: { keys: string; trigger: string }[] | null;
    try {
      bound = await invoke<{ keys: string; trigger: string }[] | null>("shortcuts_portal_bind", { shortcuts: combinations.map((keys) => [keys, label(keys)]) });
    } catch {
      this.note = "Your desktop doesn't offer system-wide hotkeys to apps, so these work while Invid Desktop has the focus. KDE Plasma and GNOME 48 or later offer them.";
      return true;
    }
    if (bound === null) return false;
    // Bound, so this must be let go even when overtaken: release() does it.
    this.portal = true;
    if (generation !== this.generation) return true;
    this.unlistenPortal = await listen<{ keys: string; down: boolean }>("portal-shortcut", ({ payload }) => {
      if (this.global.has(payload.keys)) this.fire(payload.keys, payload.down);
    });
    for (const keys of combinations) {
      const given = bound.find((shortcut) => shortcut.keys === keys);
      if (!given) {
        this.failed.push(keys);
        continue;
      }
      this.global.add(keys);
      if (given.trigger) this.triggers[keys] = given.trigger;
    }
    return true;
  }

  private fire(keys: string, down: boolean): void {
    // A held key repeats; act on the first press only.
    if (down === this.held.has(keys)) return;
    if (down) this.held.add(keys);
    else this.held.delete(keys);
    for (const hotkey of this.bound) {
      if (hotkey.keys !== keys) continue;
      const hold = HOTKEY_ACTIONS.find((action) => action.id === hotkey.action)?.hold;
      if (down || hold) this.handler(hotkey.action, down);
    }
  }

  private readonly onKeyDown = (event: KeyboardEvent) => {
    const keys = keysOf(event);
    if (!keys || this.global.has(keys) || !this.bound.some((hotkey) => hotkey.keys === keys)) return;
    // A plain key is for typing while a text field has the focus.
    const target = event.target as HTMLElement | null;
    const typing = target?.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target?.tagName ?? "");
    if (typing && isBareKey(keys)) return;
    if (target?.closest?.("[data-hotkey-capture]")) return;
    event.preventDefault();
    this.fire(keys, true);
  };

  private readonly onKeyUp = (event: KeyboardEvent) => {
    // The modifiers may already be up: release whatever this key was holding.
    for (const keys of [...this.held]) {
      if (!this.global.has(keys) && keys.split("+").pop() === event.code) this.fire(keys, false);
    }
  };

  private readonly onBlur = () => {
    for (const keys of [...this.held]) {
      if (!this.global.has(keys)) this.fire(keys, false);
    }
  };

  /** Lets go of every key, system-wide ones included. */
  async release(): Promise<void> {
    for (const keys of [...this.held]) this.fire(keys, false);
    this.bound = [];
    if (this.listening) {
      document.removeEventListener("keydown", this.onKeyDown, true);
      document.removeEventListener("keyup", this.onKeyUp, true);
      window.removeEventListener("blur", this.onBlur);
      this.listening = false;
    }
    if (this.portal) {
      this.portal = false;
      this.global.clear();
      this.unlistenPortal?.();
      this.unlistenPortal = undefined;
      await invoke("shortcuts_portal_release").catch(() => undefined);
      return;
    }
    if (this.global.size === 0) return;
    const registered = [...this.global];
    this.global.clear();
    const api = await import("@tauri-apps/plugin-global-shortcut").catch(() => null) as GlobalShortcuts | null;
    for (const keys of registered) await api?.unregister(keys).catch(() => undefined);
  }

  /** Releases every key once any bind in progress has finished. */
  stop(): void {
    this.generation += 1;
    const run = this.queue.then(() => this.release());
    this.queue = run.catch(() => undefined);
  }
}
