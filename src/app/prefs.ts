import sound from "../assets/sounds/notification.mp3";

export interface Prefs {
  /** Play a sound when a message arrives. */
  sound: boolean;
  /** Also play it while this window has focus. */
  soundFocused: boolean;
}

const KEY = "invid.prefs";
const defaults: Prefs = { sound: true, soundFocused: false };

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

export function playMessageSound(prefs: Prefs): void {
  if (!prefs.sound || (document.hasFocus() && !prefs.soundFocused)) return;
  const audio = new Audio(sound);
  audio.volume = 0.6;
  void audio.play().catch(() => undefined);
}
