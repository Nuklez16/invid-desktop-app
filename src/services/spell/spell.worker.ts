// The spelling checker, off the main thread: building it from the dictionary
// takes a moment, and suggestions take a few milliseconds each.
import nspell from "nspell";

export type SpellRequest =
  | { type: "load"; aff: string; dic: string; personal: string[] }
  | { type: "check"; id: number; words: string[] }
  | { type: "suggest"; id: number; word: string }
  | { type: "add"; word: string };

export type SpellReply =
  | { type: "check"; id: number; wrong: string[] }
  | { type: "suggest"; id: number; suggestions: string[] }
  | { type: "failed"; message: string };

let checker: Promise<ReturnType<typeof nspell>> | null = null;
const post = (reply: SpellReply) => (self as unknown as Worker).postMessage(reply);

async function load(aff: string, dic: string, personal: string[]) {
  const read = async (url: string) => {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`The dictionary didn't load (${response.status}).`);
    return response.text();
  };
  const [affix, words] = await Promise.all([read(aff), read(dic)]);
  const spell = nspell(affix, words);
  for (const word of personal) spell.add(word);
  return spell;
}

/**
 * Two letters swapped is the commonest slip ("teh"), and the checker ranks
 * those fixes low or not at all: they come first, then its own suggestions.
 */
function suggestionsFor(spell: ReturnType<typeof nspell>, word: string): string[] {
  const swapped: string[] = [];
  for (let at = 0; at < word.length - 1; at += 1) {
    const candidate = word.slice(0, at) + word[at + 1] + word[at] + word.slice(at + 2);
    if (candidate !== word && spell.correct(candidate)) swapped.push(candidate);
  }
  return [...new Set([...swapped, ...spell.suggest(word)])];
}

self.onmessage = async ({ data }: MessageEvent<SpellRequest>) => {
  if (data.type === "load") {
    checker ??= load(data.aff, data.dic, data.personal);
    checker.catch((failure: unknown) => post({ type: "failed", message: failure instanceof Error ? failure.message : String(failure) }));
    return;
  }
  if (!checker) return;
  const spell = await checker.catch(() => null);
  if (!spell) return;
  if (data.type === "check") post({ type: "check", id: data.id, wrong: data.words.filter((word) => !spell.correct(word)) });
  else if (data.type === "suggest") post({ type: "suggest", id: data.id, suggestions: suggestionsFor(spell, data.word) });
  else spell.add(data.word);
};
