// The player page's messaging, with fake YouTube APIs: buffering told apart
// from playing, the speeds offered, a change of speed, and the person's seeks
// still seen. The real players are not reached.
//   node native/watch/tests/player.mjs
import { readFileSync } from "node:fs";
import { join } from "node:path";
import vm from "node:vm";
import assert from "node:assert/strict";
const html = readFileSync(join(import.meta.dirname, "../src/player.html"), "utf8");
const script = html.match(/<script>([\s\S]*)<\/script>/)[1];
const said = [];
let tick = null, clock = 1_000_000;
const el = () => ({ classList: { toggle() {} }, appendChild() {}, set src(v) {} });
let ytState = -1, ytTime = 0, ytRate = 1, rateCalls = [];
const YT = {
  PlayerState: { ENDED: 0, PLAYING: 1, PAUSED: 2, BUFFERING: 3, CUED: 5 },
  Player: function (id, opts) {
    this.getCurrentTime = () => ytTime; this.getDuration = () => 100;
    this.getPlayerState = () => ytState; this.setVolume = () => {};
    this.seekTo = (s) => { ytTime = s; }; this.playVideo = () => { ytState = 1; };
    this.pauseVideo = () => { ytState = 2; }; this.getPlaybackRate = () => ytRate;
    this.setPlaybackRate = (r) => { ytRate = r; rateCalls.push(r); };
    this.getAvailablePlaybackRates = () => [0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];
    setTimeout(() => opts.events.onReady(), 0);
  },
};
const ctx = {
  window: { ipc: { postMessage: (m) => said.push(JSON.parse(m)) } },
  document: { getElementById: el, createElement: el, head: { appendChild() {} } },
  Date: { now: () => clock }, setInterval: (f) => { tick = f; }, setTimeout, Promise, JSON, Math, Array, YT, location: { origin: "http://127.0.0.1:1" },
};
ctx.window.window = ctx.window;
vm.createContext(ctx);
vm.runInContext(script, ctx);
const invid = ctx.window.invid;
assert.deepEqual(said.shift(), { loaded: true });
invid.run({ load: { provider: "youtube", mediaId: "M7lc1UVf-VE", url: "u", startMs: 0, playing: true } });
ctx.window.onYouTubeIframeAPIReady();
await new Promise((r) => setTimeout(r, 10));
assert(said.some((m) => m.ready));
const rates = said.find((m) => m.rates);
assert.deepEqual(rates.rates, [0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2]);
assert.deepEqual(rateCalls, [1]);
said.length = 0;
const step = (ms) => { clock += ms; tick(); return said.at(-1); };
clock += 4000; // past the quiet time
ytState = 1; ytTime = 10; tick();
// Buffering is told apart from playing, still counted as playing.
ytState = 3;
let m = step(500);
assert.equal(m.playing, true); assert.equal(m.buffering, true);
ytState = 1; ytTime = 10.5; m = step(500);
assert.equal(m.buffering, false);
// A change of speed: time runs faster without counting as the person's seek,
// and it doesn't quiet the seek check.
invid.run({ rate: 125 });
assert.equal(ytRate, 1.25);
for (let i = 0; i < 6; i++) { ytTime += 0.625; step(500); }
assert(!said.some((x) => x.user), JSON.stringify(said));
// The person seeks 30 s ahead while it plays faster: seen.
ytTime += 30; step(500);
assert(said.some((x) => x.user === "seek"), JSON.stringify(said.slice(-2)));
// A seek that buffers is still seen.
said.length = 0; clock += 4000; ytTime = 50; tick();
ytTime = 90; ytState = 3; step(500);
assert(said.some((x) => x.user === "seek"));
invid.run({ rate: 100 });
assert.equal(ytRate, 1);
console.log("player.html: buffering, speeds and seek detection OK");
