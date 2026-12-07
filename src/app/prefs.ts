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
}

const KEY = "invid.prefs";
const defaults: Prefs = { muted: false, sound: true, soundFocused: false, desktop: true, flash: true };

export function loadPrefs(): Prefs {
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(KEY) || "{}") };
  } catch {
    return defaults;
  }
}

export function savePrefs(prefs: Prefs): void {
  localStorage.setItem(KEY, JSON.stringify(prefs));
}

/**
 * Calls back when another window (the tray menu) changes the settings. Both
 * windows share this origin's local storage, which reports the change.
 */
export function onPrefsChanged(callback: (prefs: Prefs) => void): () => void {
  const listener = (event: StorageEvent) => {
    if (event.key === KEY) callback(loadPrefs());
  };
  window.addEventListener("storage", listener);
  return () => window.removeEventListener("storage", listener);
}

export function playMessageSound(prefs: Prefs): void {
  if (prefs.muted || !prefs.sound || (document.hasFocus() && !prefs.soundFocused)) return;
  const audio = new Audio(sound);
  audio.volume = 0.6;
  void audio.play().catch(() => undefined);
}
