// The sounds the app makes for voice events, as TeamSpeak's sound packs do:
// a tone or a spoken phrase when you mute, someone joins your channel, the
// connection drops and so on. Two packs are built in (tones made here, and
// phrases spoken by the system's voice); a person can also import a pack of
// their own audio files, which is kept in the browser's database.

import { loadVoicePrefs } from "./prefs.ts";

export interface SoundEvent {
  id: string;
  label: string;
  /** What the spoken pack says. */
  phrase: string;
  /** The built-in tone: frequencies in hertz, played one after another. */
  tones: number[];
}

/** Every event a pack can have a sound for. A custom pack names its files after the ids. */
export const SOUND_EVENTS: SoundEvent[] = [
  { id: "connected", label: "Connected to a server", phrase: "Connected", tones: [523, 659, 784] },
  { id: "disconnected", label: "Disconnected", phrase: "Disconnected", tones: [784, 659, 523] },
  { id: "connection_lost", label: "Connection lost", phrase: "Connection lost", tones: [440, 330, 220] },
  { id: "mic_muted", label: "Microphone muted", phrase: "Microphone muted", tones: [520, 390] },
  { id: "mic_unmuted", label: "Microphone unmuted", phrase: "Microphone activated", tones: [390, 520] },
  { id: "sound_muted", label: "Deafened", phrase: "Sound muted", tones: [440, 294] },
  { id: "sound_unmuted", label: "Undeafened", phrase: "Sound resumed", tones: [294, 440] },
  { id: "user_joined", label: "Someone joined your channel", phrase: "User joined your channel", tones: [660, 880] },
  { id: "user_left", label: "Someone left your channel", phrase: "User left your channel", tones: [880, 660] },
  { id: "channel_switched", label: "You changed channel", phrase: "Channel switched", tones: [587, 740] },
  { id: "moved", label: "You were moved", phrase: "You were moved", tones: [587, 494, 587] },
  { id: "kicked", label: "You were kicked", phrase: "You were kicked from the server", tones: [392, 311, 233] },
  { id: "server_muted", label: "Muted by an admin", phrase: "You were muted", tones: [349, 262] },
  { id: "poke", label: "You were poked", phrase: "You were poked", tones: [988, 1319, 988, 1319] },
  { id: "message", label: "New text message", phrase: "Message received", tones: [988] },
  { id: "share_started", label: "A screen share started", phrase: "Screen share started", tones: [698, 880, 1047] },
  { id: "ptt_on", label: "Push-to-talk pressed", phrase: "", tones: [1175] },
  { id: "ptt_off", label: "Push-to-talk released", phrase: "", tones: [880] },
];

/**
 * The voice mention sound: someone mentioned you on a voice server
 * (notifications.ts). Kept out of SOUND_EVENTS because it has its own switch
 * and volume (`mentionSound`, `mentionVolume`) rather than the pack's; a
 * custom pack may still carry it as `mention.wav` and the spoken pack says it.
 * Separate from the Invid.au message sound.
 */
export const MENTION_SOUND: SoundEvent = { id: "mention", label: "You were mentioned", phrase: "You were mentioned", tones: [784, 1175, 1568] };

/** Events that are quiet unless switched on: they would sound constantly. */
export const QUIET_BY_DEFAULT = ["ptt_on", "ptt_off", "message"];

export const BUILT_IN_PACKS = [
  { id: "tones", name: "Tones" },
  { id: "spoken", name: "Spoken (system voice)" },
  { id: "off", name: "No sounds" },
];

export interface CustomPack {
  id: string;
  name: string;
  /** Audio by event id. Events without a file fall back to the tone. */
  files: Record<string, Blob>;
}

// Custom packs live in IndexedDB: local storage cannot hold audio.

const DATABASE = "invid-voice";
const STORE = "sound-packs";

function database(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(DATABASE, 1);
    open.onupgradeneeded = () => open.result.createObjectStore(STORE, { keyPath: "id" });
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error ?? new Error("The sound pack store could not be opened."));
  });
}

async function store<T>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  const db = await database();
  try {
    return await new Promise<T>((resolve, reject) => {
      const request = work(db.transaction(STORE, mode).objectStore(STORE));
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error ?? new Error("The sound pack could not be saved."));
    });
  } finally {
    db.close();
  }
}

let packs: Promise<CustomPack[]> | undefined;

/** Migration must distinguish an unreadable store from an empty one. */
export function packsForMigration(): Promise<CustomPack[]> {
  return store<CustomPack[]>("readonly", (items) => items.getAll());
}

export function customPacks(): Promise<CustomPack[]> {
  packs ??= store<CustomPack[]>("readonly", (items) => items.getAll()).catch(() => []);
  return packs;
}

const AUDIO_FILE = /\.(wav|mp3|ogg|oga|opus|m4a|flac|webm)$/i;
/** A pack is a handful of short clips; this keeps a mistaken folder out. */
const PACK_MAX_BYTES = 20 * 1024 * 1024;

/**
 * Makes a pack from a folder of audio files named after the events, such as
 * `mic_muted.wav` or `user_joined.mp3`. Files with other names are ignored.
 */
export async function importPack(files: File[]): Promise<CustomPack> {
  const known = new Set([...SOUND_EVENTS, MENTION_SOUND].map((event) => event.id));
  const found: Record<string, Blob> = {};
  let size = 0;
  for (const file of files) {
    const id = file.name.replace(AUDIO_FILE, "").toLowerCase().replace(/[\s-]+/g, "_");
    if (!AUDIO_FILE.test(file.name) || !known.has(id)) continue;
    size += file.size;
    found[id] = file.slice(0, file.size, file.type);
  }
  if (Object.keys(found).length === 0) {
    throw new Error("No sound files were found. Name each file after its event, such as mic_muted.wav or user_joined.mp3.");
  }
  if (size > PACK_MAX_BYTES) throw new Error("That pack is larger than 20 MB. Sound packs are short clips.");
  const folder = (files[0] as File & { webkitRelativePath?: string }).webkitRelativePath?.split("/")[0];
  const pack: CustomPack = { id: crypto.randomUUID(), name: (folder || "Custom pack").slice(0, 40), files: found };
  await store("readwrite", (items) => items.put(pack));
  packs = undefined;
  return pack;
}

export async function removePack(id: string): Promise<void> {
  await store("readwrite", (items) => items.delete(id));
  packs = undefined;
}

// Playing

let context: AudioContext | undefined;
let playing: HTMLAudioElement | undefined;
/** The events played, most recent last, for the settings screen and tests. */
export const played: string[] = [];

function tone(frequencies: number[], volume: number, outputId: string): void {
  try {
    context ??= new AudioContext();
  } catch {
    return;
  }
  const audio = context;
  if (audio.state === "suspended") void audio.resume().catch(() => undefined);
  const sink = (audio as AudioContext & { setSinkId?: (id: string) => Promise<void> }).setSinkId;
  if (sink) void sink.call(audio, outputId).catch(() => undefined);
  const step = 0.09;
  frequencies.forEach((frequency, index) => {
    const start = audio.currentTime + index * step;
    const oscillator = audio.createOscillator();
    const gain = audio.createGain();
    oscillator.type = "sine";
    oscillator.frequency.value = frequency;
    // A short swell and fade, so the tone does not click.
    gain.gain.setValueAtTime(0, start);
    gain.gain.linearRampToValueAtTime(volume * 0.35, start + 0.012);
    gain.gain.exponentialRampToValueAtTime(0.0001, start + step * 1.6);
    oscillator.connect(gain).connect(audio.destination);
    oscillator.start(start);
    oscillator.stop(start + step * 1.7);
  });
}

function speak(phrase: string, volume: number): boolean {
  if (!phrase || typeof speechSynthesis === "undefined") return false;
  const utterance = new SpeechSynthesisUtterance(phrase);
  utterance.volume = volume;
  utterance.rate = 1.1;
  // The newest event matters most: do not queue behind an older phrase.
  speechSynthesis.cancel();
  speechSynthesis.speak(utterance);
  return true;
}

async function clip(blob: Blob, volume: number, outputId: string): Promise<void> {
  // Pausing does not fire `ended`, so the clip cut short lets go of its URL here.
  if (playing) {
    playing.pause();
    URL.revokeObjectURL(playing.src);
  }
  const element = new Audio(URL.createObjectURL(blob));
  playing = element;
  element.volume = volume;
  element.onended = element.onerror = () => URL.revokeObjectURL(element.src);
  const sink = (element as HTMLAudioElement & { setSinkId?: (id: string) => Promise<void> }).setSinkId;
  if (sink && outputId) await sink.call(element, outputId).catch(() => undefined);
  await element.play().catch(() => undefined);
}

/**
 * Plays the sound for an event from the chosen pack. `always` plays it even
 * when the person has switched that event off, for the preview buttons.
 */
export function playSound(id: string, always = false): void {
  const prefs = loadVoicePrefs();
  const event = SOUND_EVENTS.find((item) => item.id === id);
  if (!event || prefs.soundPack === "off") return;
  if (!always && soundOff(prefs.soundsOff, id)) return;
  playEvent(event, prefs.soundPack, prefs.soundVolume, prefs.outputId);
}

function playEvent(event: SoundEvent, pack: string, level: number, outputId: string): void {
  played.push(event.id);
  if (played.length > 50) played.shift();
  const volume = Math.min(1, Math.max(0, level));
  if (pack === "spoken" && speak(event.phrase, volume)) return;
  if (pack.startsWith("custom:")) {
    void customPacks().then((all) => {
      const file = all.find((item) => `custom:${item.id}` === pack)?.files[event.id];
      if (file) void clip(file, volume, outputId);
      else tone(event.tones, volume, outputId);
    });
    return;
  }
  tone(event.tones, volume, outputId);
}

/**
 * Plays the voice mention sound at its own volume, unless its own switch is
 * off (`always` plays it anyway, for the preview button). It follows the
 * chosen pack's style, and is a tone when the pack is "No sounds": that pack
 * silences the voice events, not mentions.
 */
export function playMentionSound(always = false): void {
  const prefs = loadVoicePrefs();
  if (!always && !prefs.mentionSound) return;
  playEvent(MENTION_SOUND, prefs.soundPack === "off" ? "tones" : prefs.soundPack, prefs.mentionVolume, prefs.outputId);
}

/**
 * Whether an event is silent. `soundsOff` lists what the person changed from
 * the default: an event that is quiet by default is on when listed.
 */
export const soundOff = (soundsOff: string[], id: string) => QUIET_BY_DEFAULT.includes(id) !== soundsOff.includes(id);
