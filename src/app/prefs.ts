import sound from "../assets/sounds/notification.mp3";

export interface Prefs {
  /** Silences sounds, desktop notifications and taskbar flashes. Set from the tray too. */
  muted: boolean;
  /** Play a sound when a message arrives. */
  sound: boolean;
  /** Also play it while this window has focus. */
  soundFocused: boolean;
  /** Show a desktop notification for a message while the window is not in front. */
  desktop: boolean;
  /** Flash the taskbar button for a message while the window is not in front. */
  flash: boolean;
  /** Underline misspelt words in the message boxes, with suggestions on right-click. */
  spellcheck: boolean;
}

const KEY = "invid.prefs";
const defaults: Prefs = { muted: false, sound: true, soundFocused: false, desktop: true, flash: true, spellcheck: true };
/** Tells this window's listeners; other windows hear of it through storage events. */
const here = new EventTarget();

export function loadPrefs(): Prefs {
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(KEY) || "{}") };
  } catch {
    return defaults;
  }
}

export function savePrefs(prefs: Prefs): void {
  localStorage.setItem(KEY, JSON.stringify(prefs));
  here.dispatchEvent(new Event("change"));
}

/**
 * Calls back when the settings change: in this window, or in another (the
 * tray menu), as the local storage both windows share reports it.
 */
export function onPrefsChanged(callback: (prefs: Prefs) => void): () => void {
  const listener = (event: StorageEvent) => {
    if (event.key === KEY) callback(loadPrefs());
  };
  const local = () => callback(loadPrefs());
  window.addEventListener("storage", listener);
  here.addEventListener("change", local);
  return () => {
    window.removeEventListener("storage", listener);
    here.removeEventListener("change", local);
  };
}

export function playMessageSound(prefs: Prefs): void {
  if (prefs.muted || !prefs.sound || (document.hasFocus() && !prefs.soundFocused)) return;
  const audio = new Audio(sound);
  audio.volume = 0.6;
  void audio.play().catch(() => undefined);
}
