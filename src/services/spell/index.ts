// Spell checking for the message boxes, in Australian English. The app does
// it itself rather than leave it to the WebView: WebKitGTK has it off, and the
// app's own right-click menu (contextMenu.tsx) replaces the one that would
// carry WebView2's suggestions. The checker runs in a worker; this keeps the
// answers, the person's own dictionary, and the words ignored this session.
import affUrl from "#dictionary/index.aff?url&no-inline";
import dicUrl from "#dictionary/index.dic?url&no-inline";
import { loadPrefs, onPrefsChanged } from "../../app/prefs";
import type { SpellReply, SpellRequest } from "./spell.worker";
import SpellWorker from "./spell.worker.ts?worker";
import type { Word } from "./words";

export { wordsToCheck, type Word } from "./words";

const PERSONAL_KEY = "invid.spell.words";

/** Each word asked about: true when misspelt. */
const verdicts = new Map<string, boolean>();
const asking = new Set<string>();
const ignored = new Set<string>();
const listeners = new Set<() => void>();
const waiting = new Map<number, (suggestions: string[]) => void>();
let worker: Worker | null = null;
let nextId = 1;
let queued: string[] = [];
let failed = false;

function personal(): string[] {
  try {
    const words = JSON.parse(localStorage.getItem(PERSONAL_KEY) || "[]");
    return Array.isArray(words) ? words.filter((word): word is string => typeof word === "string") : [];
  } catch {
    return [];
  }
}

const notify = () => {
  for (const listener of listeners) listener();
};

function send(request: SpellRequest) {
  if (!worker) {
    worker = new SpellWorker();
    worker.onmessage = ({ data }: MessageEvent<SpellReply>) => {
      if (data.type === "check") {
        for (const word of asking) if (!verdicts.has(word)) verdicts.set(word, false);
        for (const word of data.wrong) verdicts.set(word, true);
        asking.clear();
        notify();
      } else if (data.type === "suggest") {
        waiting.get(data.id)?.(data.suggestions);
        waiting.delete(data.id);
      } else {
        // No dictionary, no underlines: typing goes on as before.
        failed = true;
        console.warn(`Spell checking is off: ${data.message}`);
      }
    };
    worker.postMessage({
      type: "load",
      aff: new URL(affUrl, location.href).href,
      dic: new URL(dicUrl, location.href).href,
      personal: personal(),
    } satisfies SpellRequest);
  }
  worker.postMessage(request);
}

/** Whether to check spelling: the Messages setting. */
export function spellEnabled(): boolean {
  return loadPrefs().spellcheck && !failed;
}

/**
 * Whether a word is misspelt, as far as is known yet. A word not seen before
 * is sent to the checker; subscribers hear when its answer is in.
 */
export function misspelt(word: string): boolean {
  if (ignored.has(word)) return false;
  const verdict = verdicts.get(word);
  if (verdict !== undefined) return verdict;
  if (!asking.has(word) && !queued.includes(word)) {
    queued.push(word);
    if (queued.length === 1) {
      queueMicrotask(() => {
        const words = queued;
        queued = [];
        for (const each of words) asking.add(each);
        send({ type: "check", id: nextId++, words });
      });
    }
  }
  return false;
}

export function suggest(word: string): Promise<string[]> {
  return new Promise((resolve) => {
    const id = nextId++;
    waiting.set(id, resolve);
    send({ type: "suggest", id, word });
    // A checker that never answers leaves the menu without suggestions, not unopened.
    setTimeout(() => {
      if (waiting.delete(id)) resolve([]);
    }, 1500);
  });
}

/** Adds a word to this person's dictionary, kept on this computer. */
export function addToDictionary(word: string): void {
  const words = personal();
  if (!words.includes(word)) {
    words.push(word);
    try {
      localStorage.setItem(PERSONAL_KEY, JSON.stringify(words));
    } catch {
      // Not kept past this session; it is still added below.
    }
  }
  send({ type: "add", word });
  verdicts.set(word, false);
  notify();
}

/** Leaves a word alone until the app closes. */
export function ignoreWord(word: string): void {
  ignored.add(word);
  notify();
}

/** Calls back when answers come in, words are added or ignored, or the setting changes. */
export function onSpellChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
onPrefsChanged(notify);

/** Finds the misspelt word drawn under a point, per field (SpellLayer registers it). */
const finders = new WeakMap<HTMLTextAreaElement, (x: number, y: number) => Word | null>();

export function registerField(field: HTMLTextAreaElement, finder: (x: number, y: number) => Word | null): () => void {
  finders.set(field, finder);
  return () => {
    if (finders.get(field) === finder) finders.delete(field);
  };
}

export function misspeltAt(field: HTMLTextAreaElement, x: number, y: number): Word | null {
  return spellEnabled() ? finders.get(field)?.(x, y) ?? null : null;
}
