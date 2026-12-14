// What each hotkey does while connected, and keeping the keys bound to the
// settings: rebound only when the keys or their system-wide switch change,
// not on every other setting saved (a volume slider saves many times a second).

import { voiceDevices } from "./audioDevices";
import { Hotkeys } from "./hotkeys";
import type { Media } from "./media";
import { loadVoicePrefs, saveVoicePrefs, type VoicePrefs } from "./prefs";
import { playSound } from "./sounds";
import type { StateStore } from "./state";

export interface HotkeyHost {
  readonly store: StateStore;
  readonly media: Media;
  setMuted(muted: boolean): void;
  setDeafened(deafened: boolean): void;
  stopShare(): Promise<void>;
  openShareMenu(): void;
  setAway(away: boolean, message?: string): void;
  disconnect(): Promise<void>;
  notice(title: string, message: string): void;
}

/** What of the settings decides which keys are bound and how. */
const bindingOf = (prefs: VoicePrefs) => JSON.stringify([prefs.globalHotkeys, prefs.hotkeys.map(({ action, keys }) => [action, keys])]);

export class HotkeyActions {
  private readonly hotkeys: Hotkeys;
  /** The binding in place, or null while nothing is bound. */
  private binding: string | null = null;

  constructor(private readonly host: HotkeyHost) {
    this.hotkeys = new Hotkeys((action, down) => this.run(action, down));
  }

  /** Binds the keys in the settings. With `onlyIfChanged`, does nothing when they are bound already. */
  bind(prefs: VoicePrefs = loadVoicePrefs(), onlyIfChanged = false): void {
    const binding = bindingOf(prefs);
    if (onlyIfChanged && binding === this.binding) return;
    this.binding = binding;
    this.hotkeys.bind(prefs.hotkeys, prefs.globalHotkeys).then(() => {
      if (this.binding !== binding) return;
      const { failed, note, triggers } = this.hotkeys;
      const state = this.host.store.state;
      const shown = state.hotkeysFailed;
      const sameFailed = failed.length === shown.length && failed.every((keys) => shown.includes(keys));
      const sameTriggers = JSON.stringify(triggers) === JSON.stringify(state.hotkeysTriggers);
      if (sameFailed && note === state.hotkeysNote && sameTriggers) return;
      this.host.store.set({ hotkeysFailed: [...failed], hotkeysNote: note, hotkeysTriggers: { ...triggers } });
    }).catch(() => undefined);
  }

  /** Lets go of every key, system-wide ones included. */
  stop(): void {
    this.binding = null;
    this.hotkeys.stop();
  }

  /** A bound key was pressed, or let go for the actions that are held. */
  private run(action: string, down: boolean): void {
    const { store, media } = this.host;
    const state = store.state;
    const prefs = loadVoicePrefs();
    const cycle = async (kind: "audioinput" | "audiooutput", key: "inputId" | "outputId", what: string) => {
      const devices = (await voiceDevices().catch(() => []))
        .filter((device) => device.kind === kind && device.deviceId && device.deviceId !== "default" && device.deviceId !== "communications");
      if (devices.length === 0) return;
      const next = devices[(devices.findIndex((device) => device.deviceId === prefs[key]) + 1) % devices.length];
      saveVoicePrefs({ ...loadVoicePrefs(), [key]: next.deviceId });
      this.host.notice(what, next.label || "Switched");
    };
    switch (action) {
      case "ptt":
        media.setTalkKey(down);
        if (prefs.transmit === "ptt" && !state.muted) playSound(down ? "ptt_on" : "ptt_off");
        break;
      case "push_mute":
        media.setMuteKey(down);
        store.set({ pushMuted: down });
        break;
      case "toggle_mute":
        if (!state.me?.serverMuted) this.host.setMuted(!state.muted);
        break;
      case "toggle_deafen":
        this.host.setDeafened(!state.deafened);
        break;
      case "next_input":
        void cycle("audioinput", "inputId", "Microphone");
        break;
      case "next_output":
        void cycle("audiooutput", "outputId", "Speakers");
        break;
      case "toggle_transmit": {
        const transmit = prefs.transmit === "ptt" ? "voice" : "ptt";
        saveVoicePrefs({ ...prefs, transmit });
        this.host.notice("Microphone", transmit === "ptt" ? "Push to talk" : "Voice activation");
        break;
      }
      case "toggle_streams":
        this.host.notice("Screen shares", media.toggleStreamsMuted() ? "Sound muted" : "Sound on");
        break;
      case "volume_up":
      case "volume_down": {
        const outputVolume = Math.min(1, Math.max(0, Math.round((prefs.outputVolume + (action === "volume_up" ? 0.1 : -0.1)) * 10) / 10));
        saveVoicePrefs({ ...prefs, outputVolume });
        break;
      }
      case "toggle_share":
        // Starting needs a source picked, so the key opens the popover for that.
        if (state.share) void this.host.stopShare().catch(() => undefined);
        else if (state.media === "on") this.host.openShareMenu();
        break;
      case "toggle_away":
        this.host.setAway(!state.away, prefs.awayMessage);
        break;
      case "disconnect":
        void this.host.disconnect();
        break;
      default:
        break;
    }
  }
}
