import assert from "node:assert/strict";
import test from "node:test";
import { wordsToCheck } from "./words.ts";

const texts = (text: string, caret: number | null = null) => wordsToCheck(text, caret).map((word) => word.text);

test("prose words with their offsets; apostrophes inside a word stay, curly ones read straight", () => {
  assert.deepEqual(wordsToCheck("Helo wrld"), [{ start: 0, end: 4, text: "Helo" }, { start: 5, end: 9, text: "wrld" }]);
  assert.deepEqual(texts("don’t stop the players' fun"), ["don't", "stop", "the", "players", "fun"]);
});

test("links, addresses, code, mentions and emoji codes are not prose", () => {
  assert.deepEqual(texts("see https://exampel.com/pth and www.foo.bar ok"), ["see", "and", "ok"]);
  assert.deepEqual(texts("mail sam@exampel.com now"), ["mail", "now"]);
  assert.deepEqual(texts("run `npm instal` then `unfinishd"), ["run", "then"]);
  assert.deepEqual(texts("hi <@12> and <@&abc> @samm #genral :thumbsup: yes"), ["hi", "and", "yes"]);
});

test("single letters, words by digits, acronyms and CamelCase are skipped", () => {
  assert.deepEqual(texts("a mp4 file v2 snake_case NASA iPhone Hello"), ["file", "Hello"]);
});

test("the word being typed at the caret waits until it is finished", () => {
  assert.deepEqual(texts("teh quik", 8), ["teh"]);
  assert.deepEqual(texts("teh quik ", 9), ["teh", "quik"]);
  assert.deepEqual(texts("teh quik", 2), ["teh", "quik"]);
});
