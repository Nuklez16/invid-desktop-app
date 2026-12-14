import assert from "node:assert/strict";
import { test } from "node:test";
import { loadResume, saveResume, startupTarget, type ResumePoint } from "./resume.ts";

const home = { host: "voice.example.com", port: 9987, name: "Home" };
const work = { host: "10.0.0.5", port: 9000, name: "Work" };
const at = (bookmark: { host: string; port: number }, channelId: string | null = null, channelName: string | null = null): ResumePoint =>
  ({ host: bookmark.host, port: bookmark.port, channelId, channelName });

test("nothing remembered and no startup server: no connect", () => {
  assert.equal(startupTarget(null, [home, work]), null);
});

test("goes back to the server and channel the app closed in", () => {
  const target = startupTarget(at(work, "c1", "Lobby"), [home, { ...work, pin: "ab" }]);
  assert.deepEqual(target, { bookmark: { ...work, pin: "ab" }, channelId: "c1", channelName: "Lobby" });
});

test("the place the app closed in beats the startup server", () => {
  const target = startupTarget(at(work), [{ ...home, startup: true }, work]);
  assert.equal(target?.bookmark.name, "Work");
  assert.equal(target?.channelId, null);
});

test("host names compare without case", () => {
  assert.equal(startupTarget(at({ host: "VOICE.example.com", port: 9987 }), [home])?.bookmark.name, "Home");
});

test("a server removed from the saved list is not gone back to; the startup server is used", () => {
  const target = startupTarget(at({ host: "gone.example", port: 9987 }, "c1"), [home, { ...work, startup: true }]);
  assert.deepEqual(target, { bookmark: { ...work, startup: true }, channelId: null, channelName: null });
});

test("the resume point round-trips through storage and is forgotten with null", () => {
  const store = new Map<string, string>();
  (globalThis as { localStorage?: unknown }).localStorage = {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => void store.set(key, value),
    removeItem: (key: string) => void store.delete(key),
  };
  assert.equal(loadResume(), null);
  saveResume(at(work, "c1", "Lobby"));
  assert.deepEqual(loadResume(), at(work, "c1", "Lobby"));
  saveResume(null);
  assert.equal(loadResume(), null);
  store.set("invid.voice.resume", "{not json");
  assert.equal(loadResume(), null);
  store.set("invid.voice.resume", JSON.stringify({ host: "x", port: "9987" }));
  assert.equal(loadResume(), null);
});
