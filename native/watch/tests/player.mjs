// The player page's messaging, with fake provider APIs: buffering told apart
// from playing, the speeds offered, a change of speed, and the person's seeks
// still seen; then what each other provider's player is asked and says. The
// real players are not reached.
//   node native/watch/tests/player.mjs
import { readFileSync } from "node:fs";
import { join } from "node:path";
import vm from "node:vm";
import assert from "node:assert/strict";
const html = readFileSync(join(import.meta.dirname, "../src/player.html"), "utf8");
const script = html.match(/<script>([\s\S]*)<\/script>/)[1];
const said = [];
let tick = null, clock = 1_000_000;
const el = () => ({
  hidden: false, children: [],
  classList: { toggle(name, on) { this.on = on; } },
  appendChild() {}, replaceChildren(...c) { this.children = c; },
});
const byId = {}, scripts = [], listeners = [];
const get = (id) => (byId[id] ??= el());
const shown = () => Object.keys(byId).filter((id) => !byId[id].classList.on);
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
let waits = [], real = true;
const ctx = {
  window: { ipc: { postMessage: (m) => said.push(JSON.parse(m)) } },
  document: {
    getElementById: get, createElement: el, head: { appendChild(s) { scripts.push(s); } },
  },
  Date: { now: () => clock }, setInterval: (f) => { tick = f; },
  // Long waits only when the test says they are over (`due`).
  setTimeout: (f, ms = 0) => {
    if (ms < 800 || real) setTimeout(f, ms); else waits.push([f, ms]);
  }, Promise, JSON, Math, Array, YT,
  location: { origin: "http://127.0.0.1:1", hostname: "127.0.0.1" },
};
ctx.window.addEventListener = (type, f) => { if (type === "message") listeners.push(f); };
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

// What waits `ms` long is over, and so much time has gone.
const due = async (ms) => {
  clock += ms;
  const over = waits.filter(([, each]) => Math.abs(each - ms) <= 50);
  waits = waits.filter((each) => !over.includes(each));
  for (const [f] of over) f();
};

// ---- The other providers ------------------------------------------------------

const wait = (ms = 5) => new Promise((r) => setTimeout(r, ms));
const load = (provider, mediaId, more = {}) => {
  said.length = 0;
  invid.run({ load: { provider, mediaId, url: "https://x/" + mediaId, startMs: 0, playing: true, ...more } });
};
const can = () => said.find((m) => m.can)?.can;
const on = (names) => Object.fromEntries(
  ["play", "seek", "time", "volume", "mute"].map((n) => [n, names.split(" ").includes(n)]));
const frame = () => get("frame").children[0];
const arrive = (src) => {
  const s = scripts.find((s) => s.src === src);
  assert(s, src);
  s.onload();
};

// SoundCloud: steered by its widget; a pause counts once it has held.
const scEvents = {}, scCalls = [];
ctx.SC = {
  Widget: Object.assign(() => ({
    bind: (event, f) => { scEvents[event] = f; },
    getDuration: (f) => f(200_000), setVolume: (v) => scCalls.push(["volume", v]),
    seekTo: (ms) => scCalls.push(["seek", ms]), play: () => scCalls.push(["play"]),
    pause: () => scCalls.push(["pause"]), load: (url) => scCalls.push(["load", url]),
  }), { Events: { READY: "r", FINISH: "f", ERROR: "e", PLAY: "p", PAUSE: "s", PLAY_PROGRESS: "g" } }),
};
invid.run({ volume: 40 });
load("soundcloud", "a/b", { startMs: 3000 });
assert.deepEqual(can(), on("play seek time volume mute"));
arrive("https://w.soundcloud.com/player/api.js");
await wait();
assert.match(get("soundcloud").src, /auto_play=true$/);
scEvents.r();
assert.deepEqual(scCalls, [["volume", 40], ["seek", 3000], ["play"]]);
assert.deepEqual(said.at(-1), { rates: [] });
assert.deepEqual(shown(), ["soundcloud"]);
scEvents.p(); scEvents.g({ currentPosition: 4000 });
assert.deepEqual(step(500), { time: 4000, playing: true, buffering: false, duration: 200_000 });
await wait(1600); // no longer loading
scEvents.s(); await wait(850);
assert(said.some((m) => m.user === "pause" && m.ms === 4000));
scEvents.f();
assert.deepEqual(said.at(-1), { ended: true });

real = false;
// Twitch: a live channel can't be seeked and has no position.
const twitches = [];
ctx.Twitch = {
  Player: Object.assign(function (id, options) {
    Object.assign(this, { id, options, calls: [], on: {} });
    this.addEventListener = (event, f) => { this.on[event] = f; };
    for (const name of ["play", "pause", "seek", "setVolume", "setMuted"]) {
      this[name] = (...args) => { this.calls.push([name, ...args]); };
    }
    this.now = 0;
    this.getCurrentTime = () => this.now; this.getDuration = () => 3600;
    twitches.push(this);
  }, { READY: "ready", PLAY: "play", PLAYING: "playing", PAUSE: "pause", ENDED: "ended",
    PLAYBACK_BLOCKED: "blocked", SEEK: "seek", OFFLINE: "offline" }),
};
load("twitch", "channel/some_body", { startMs: 9000 });
assert.deepEqual(scCalls.at(-1), ["pause"]); // what played before stops
assert.deepEqual(can(), on("play volume mute"));
arrive("https://player.twitch.tv/js/embed/v1.js");
await wait();
let tw = twitches.at(-1);
assert.equal(tw.id, frame().id);
assert.equal(tw.options.channel, "some_body");
assert.deepEqual([...tw.options.parent], ["127.0.0.1"]);
assert.equal(tw.options.time, undefined);
tw.on.ready();
assert.deepEqual(tw.calls, [["setVolume", 0.4], ["setMuted", false]]);
assert(said.some((m) => m.ready));
assert.deepEqual(step(500), { playing: true, buffering: true }); // no picture yet
tw.on.play(); tw.on.playing();
assert.deepEqual(step(500), { playing: true, buffering: false });
clock += 4000;
invid.run({ pause: 5000 });
invid.run({ volume: 0 });
assert.deepEqual(tw.calls.slice(2), [["pause"], ["setVolume", 0], ["setMuted", true]]);
tw.on.pause();
assert(!said.some((m) => m.user)); // the app's own pause
clock += 4000;
// Catching up, it pauses for a moment: not the person.
tw.on.play(); tw.on.pause(); await due(800);
assert(!said.some((m) => m.user));
// Nor is it ever, however long: its ads and errors pause it just so. What it
// does is reported.
tw.on.play(); await due(800); clock += 4000; await due(800);
assert(!said.some((m) => m.user));
assert.deepEqual(step(500), { playing: true, buffering: false });
invid.run({ play: 0 }); tw.on.playing();
clock += 4000; said.length = 0;
tw.on.pause(); clock += 9000; await due(800);
assert(!said.some((m) => m.user));
assert.deepEqual(step(500), { playing: false, buffering: false });
// It may ignore a play: asked again until it plays, and no longer.
let tries = tw.calls.length;
invid.run({ play: 0 });
await due(1500); await due(1500);
assert.deepEqual(tw.calls.slice(tries), [["play"], ["play"], ["play"]]);
tw.on.play(); tw.on.playing();
await due(1500);
assert.equal(tw.calls.length, tries + 3);
// Nor once it is to pause.
tw.on.pause(); invid.run({ play: 0 }); invid.run({ pause: 0 });
tries = tw.calls.length;
await due(1500);
assert.equal(tw.calls.length, tries);
invid.run({ play: 0 }); tw.on.playing();
assert(!said.some((m) => "time" in m));
// No longer live: it ended, and there is nothing to show.
tw.on.offline();
assert.deepEqual(said.slice(-2), [{ ended: true }, { error: "twitch-offline" }]);
assert.equal(frame(), undefined);
// Not live to begin with, even once told to play: that is no end.
load("twitch", "channel/some_one");
await wait();
tw = twitches.at(-1);
tw.on.ready(); tw.on.blocked(); tw.on.offline();
assert.deepEqual(said.at(-1), { error: "twitch-offline" });
assert(!said.some((m) => m.ended));
// A video has a length and a position. One that stalls before its first
// picture is seeked, and a start that was lost is asked for again.
load("twitch", "video/123", { startMs: 90_000 });
await wait();
assert.deepEqual(can(), on("play seek time volume mute"));
tw = twitches.at(-1);
assert.equal(tw.options.video, "123"); assert.equal(tw.options.time, "0h1m30s");
tw.on.ready();
clock += 4000;
tw.on.pause(); tw.on.seek(); // as it loads: nobody's
assert.deepEqual(step(500), { time: 90_000, playing: true, buffering: true, duration: 3_600_000 });
await due(5000);
assert.deepEqual(tw.calls.slice(2), [["seek", 90], ["play"]]);
tw.now = 3000; // where it was last watched
tw.on.playing();
await due(2500);
assert.deepEqual(tw.calls.slice(4), [["seek", 90]]);
// Its own seek pauses it while it loads: not the person, however long. It
// means to play all the while.
tw.on.pause(); tw.on.seek();
await due(800);
for (let i = 0; i < 6; i++) {
  assert.deepEqual(step(500), { time: 90_000, playing: true, buffering: true, duration: 3_600_000 });
}
tw.now = 91; tw.on.play(); tw.on.playing();
await due(2500);
assert.equal(tw.calls.length, 5);
await due(5000); // playing: no more nudges
assert.equal(tw.calls.length, 5);
assert(!said.some((m) => m.user), JSON.stringify(said));
assert.deepEqual(step(500), { time: 91_000, playing: true, buffering: false, duration: 3_600_000 });
said.length = 0; // no reports came while the clock jumped
// Where it is already isn't sought, but a correction under a second is.
invid.run({ play: 91_200 });
assert.deepEqual(tw.calls.slice(5), [["play"]]);
invid.run({ seek: 91_800 });
assert.deepEqual(tw.calls.slice(6), [["seek", 91.8]]);
invid.run({ seek: 5000 });
assert.deepEqual(tw.calls.slice(7), [["seek", 5]]);
// It still tells the place before for a moment: not a seek of the person's.
assert.equal(step(500).time, 5000);
assert(!said.some((m) => m.user));
// The channel's player, replaced, no longer counts.
said.length = 0; twitches[0].on.ended();
assert.deepEqual(said, []);
tw.on.ended();
assert.deepEqual(said, [{ ended: true }]);
// A video that isn't there says nothing at all.
load("twitch", "video/404");
await wait();
await due(20_000);
assert.deepEqual(said.at(-1), { error: "twitch-silent" });
// The person seeks in its own bar and it loads for longer than a pause has to
// hold: a seek, and nothing else.
const playVideo = async (more = {}) => {
  load("twitch", "video/123", more);
  await wait();
  const own = twitches.at(-1);
  own.on.ready();
  if (more.playing !== false) { own.on.play(); own.on.playing(); }
  return own;
};
const users = () => said.filter((m) => m.user);
for (const seekFirst of [false, true]) {
  tw = await playVideo();
  tw.now = 10; clock += 4000; tick();
  if (seekFirst) { tw.on.seek(); tw.on.pause(); } else { tw.on.pause(); tw.on.seek(); }
  await due(800);
  tw.now = 600; step(500); step(500); step(500);
  tw.on.play(); tw.on.playing(); tw.now = 600.5; step(500);
  await due(800);
  assert.deepEqual(users(), [{ user: "seek", ms: 600_000 }]);
}
// Paused, they seek: still theirs to say.
tw = await playVideo();
tw.now = 10; clock += 4000; step(500);
tw.on.pause(); step(500); clock += 4000; step(500);
tw.on.seek(); tw.now = 900; step(500);
assert.deepEqual(users(), [{ user: "seek", ms: 900_000 }]);
// Failing, it may tell another place: nobody went there.
tw = await playVideo();
tw.now = 700; clock += 9000; step(500); step(500);
said.length = 0;
tw.on.pause(); tw.now = 0; step(500); step(500); step(500);
assert.deepEqual(users(), []);
tw = await playVideo();
tw.now = 10; clock += 4000;
// Paused in the middle of a seek, it never plays: reported so, in the end.
tw.on.pause(); clock += 4000; tw.on.seek(); // too late to be the seek's own
await due(800);
said.length = 0;
invid.run({ play: 600_500 }); tw.on.play(); tw.on.playing();
clock += 4000;
tw.on.pause(); tw.on.seek();
await due(800); await due(10_000); await due(800);
assert.deepEqual(users(), []);
assert.equal(step(500).playing, false);
// The app seeks while it is paused, and later the person presses play: it
// isn't taken back to where the app put it.
tw = await playVideo();
clock += 4000;
invid.run({ pause: 10_000 }); tw.on.pause();
clock += 4000;
invid.run({ seek: 300_000 }); tw.now = 300;
clock += 60_000;
const asked = tw.calls.length;
tw.on.play(); clock += 300; tw.on.playing();
tw.now = 302.5; await due(2500);
assert.deepEqual(tw.calls.slice(asked), []);
// Loaded paused, and played before it is ready: it starts.
load("twitch", "channel/some_body", { playing: false });
await wait();
tw = twitches.at(-1);
assert.equal(tw.options.autoplay, false);
invid.run({ play: 0 });
assert(!tw.calls.some(([name]) => name === "play"));
tw.on.ready();
assert.deepEqual(tw.calls.at(-1), ["play"]);
// Loaded paused, it stays so.
tw = await playVideo({ playing: false, startMs: 90_000 });
assert.deepEqual(tw.calls.at(-1), ["pause"]);
assert.equal(step(500).playing, false);
// Failing there, it is at 0: nobody went there.
clock += 4000; tick();
load("twitch", "video/404", { playing: false, startMs: 90_000 });
await wait();
clock += 4000; tick(); step(500);
await due(20_000);
assert.deepEqual(said.at(-1), { error: "twitch-silent" });
step(500); step(500);
assert.deepEqual(users(), []);
assert.deepEqual(said.at(-1), { error: "twitch-silent" });
// The browser won't start it by itself: said, and no one's pause.
load("twitch", "channel/some_body");
await wait();
tw = twitches.at(-1);
tw.on.ready(); tw.on.blocked(); tw.on.pause();
assert(said.some((m) => m.blocked));
clock += 4000; await due(800);
assert.deepEqual(users(), []);
assert.deepEqual(step(500), { playing: true, buffering: true });
tw.on.play(); tw.on.playing(); await due(800);
assert.deepEqual(users(), []);
assert.deepEqual(step(500), { playing: true, buffering: false });
// A clip is a frame that takes no commands and reports nothing.
load("twitch", "clip/Bold-Otter&x=1");
assert.equal(frame().src,
  "https://clips.twitch.tv/embed?clip=Bold-Otter%26x%3D1&parent=127.0.0.1&autoplay=true");
assert.deepEqual(can(), on("mute"));
// It may not take the page elsewhere.
assert.match(frame().sandbox, /^allow-scripts allow-same-origin/);
assert.doesNotMatch(frame().sandbox, /top-navigation/);
frame().onload();
assert(said.some((m) => m.ready));
said.length = 0; clock += 500; tick();
invid.run({ pause: 0 });
assert.deepEqual(said, []);
load("twitch", "nonsense");
assert.deepEqual(said.at(-1), { error: "load" });

// Kick: the same.
load("kick", "some-body");
assert.equal(frame().src, "https://player.kick.com/some-body?autoplay=true&muted=false");
assert.deepEqual(can(), on("mute"));
assert.deepEqual(shown(), ["frame"]);

// Spotify: previews, whose end it doesn't tell.
const spotifies = [];
load("spotify", "track/abc", { startMs: 2000 });
assert.deepEqual(can(), on("play seek time mute"));
ctx.window.onSpotifyIframeApiReady({
  createController(element, options, got) {
    const c = { element, options, calls: [], on: {},
      addListener(event, f) { this.on[event] = f; } };
    for (const name of ["play", "pause", "resume", "seek", "destroy"]) {
      c[name] = (...args) => { c.calls.push([name, ...args]); };
    }
    spotifies.push(c);
    got(c);
  },
});
await wait();
let sp = spotifies.at(-1);
assert.equal(sp.options.uri, "spotify:track:abc");
assert.equal(sp.element, frame());
const updates = (position, more = {}) => sp.on.playback_update({
  data: { position, duration: 29_700, isPaused: false, isBuffering: false, ...more } });
sp.on.ready();
assert.deepEqual(sp.calls, [["seek", 2], ["play"]]);
updates(2000, { isPaused: true }); // its first reports
assert(!said.some((m) => m.user));
updates(3000);
assert.deepEqual(step(500), { time: 3000, playing: true, buffering: false, duration: 29_700 });
clock += 4000;
updates(4000, { isPaused: true });
assert.deepEqual(said.at(-1), { user: "pause", ms: 4000 });
invid.run({ seek: 9000 }); // it says nothing of this one
assert.equal(step(500).time, 9000);
invid.run({ play: 9000 });
assert.deepEqual(sp.calls.slice(2), [["seek", 9], ["resume"]]);
invid.run({ volume: 60 });
assert.equal(sp.calls.length, 4);
// Between two tracks of a list it is at the end for a moment.
updates(29_700); updates(100);
await due(2000);
assert(!said.some((m) => m.ended));
updates(29_700); updates(29_700);
await due(2000);
assert.equal(said.filter((m) => m.ended).length, 1);
assert.equal(step(500).playing, false);
load("spotify", "show/def");
await wait();
assert.deepEqual(sp.calls.at(-1), ["destroy"]);
sp = spotifies.at(-1);
assert.equal(sp.options.uri, "spotify:show:def");
await due(20_000);
assert.deepEqual(said.at(-1), { error: "spotify-silent" });

// A provider the page doesn't know stops what played and is an error, never
// SoundCloud; nor does a name every object has.
for (const name of ["tiktok", "", "constructor"]) {
  const before = scCalls.length;
  load(name, "x");
  assert.deepEqual(said, [{ error: "provider" }]);
  assert.equal(scCalls.length, before);
  assert.deepEqual(shown(), []);
  assert.equal(frame(), undefined);
  clock += 500; tick();
  assert.equal(said.length, 1);
}

// A load overtaken by another before its player came doesn't start.
const count = twitches.length;
load("twitch", "video/1"); load("kick", "a-b");
await wait();
assert.equal(twitches.length, count);
assert.equal(frame().src, "https://player.kick.com/a-b?autoplay=true&muted=false");
invid.run({ stop: true });
assert.equal(frame(), undefined);
assert.deepEqual(shown(), []);
console.log("player.html: buffering, speeds and seek detection OK");
console.log("player.html: every provider's commands and reports, and unknown ones refused, OK");

// Inside a message the players' own controls are used: SoundCloud's small
// player, and the volume each was left at.
{
  const own = { ...ctx, window: { ipc: ctx.window.ipc } };
  own.window.window = own.window;
  for (const id of Object.keys(byId)) delete byId[id];
  vm.createContext(own);
  vm.runInContext(script, own);
  const run = (command) => own.window.invid.run(command);
  const from = scripts.length, calls = scCalls.length;
  run({ ownControls: true });
  const item = { provider: "soundcloud", mediaId: "a/b", url: "https://x/a/b", startMs: 0, playing: true };
  run({ load: item });
  scripts[from].onload();
  await wait();
  assert.match(get("soundcloud").src, /visual=false/);
  scEvents.r();
  run({ volume: 0 }); // the web view is muted instead
  run({ load: { ...item, provider: "twitch", mediaId: "video/1" } });
  scripts[from + 1].onload();
  await wait();
  twitches.at(-1).on.ready();
  assert.deepEqual(twitches.at(-1).calls, []);
  assert(!scCalls.slice(calls).some(([name]) => name === "volume"));
}
console.log("player.html: in a message each player keeps its own volume, OK");

// A script that couldn't be fetched is fetched again on the next try.
{
  const page = { ...ctx, window: { ipc: ctx.window.ipc } };
  page.window.window = page.window;
  vm.createContext(page);
  vm.runInContext(script, page);
  const from = scripts.length;
  const item = { provider: "twitch", mediaId: "channel/some_body", url: "u", startMs: 0, playing: true };
  page.window.invid.run({ load: item });
  scripts[from].onerror();
  await wait();
  assert.deepEqual(said.at(-1), { error: "unreachable" });
  page.window.invid.run({ load: item });
  assert.equal(scripts.length, from + 2);
}
console.log("player.html: a script that couldn't be fetched is tried again, OK");

// Paused while the player still loads, as when its message is scrolled away
// at once: it doesn't start.
for (const provider of ["youtube", "soundcloud", "spotify"]) {
  const own = { ...ctx, window: { ipc: ctx.window.ipc } };
  own.window.window = own.window;
  for (const id of Object.keys(byId)) delete byId[id];
  vm.createContext(own);
  vm.runInContext(script, own);
  const run = (command) => own.window.invid.run(command);
  const from = scripts.length, calls = scCalls.length;
  ytState = -1;
  run({ load: { provider, mediaId: "track/a", url: "https://x/a/b", startMs: 0, playing: true } });
  run({ pause: 0 });
  if (provider === "youtube") {
    own.window.onYouTubeIframeAPIReady();
    await wait();
    assert.equal(ytState, 2);
  } else if (provider === "soundcloud") {
    scripts[from].onload();
    await wait();
    assert.match(get("soundcloud").src, /auto_play=false/);
    scEvents.r();
    assert(!scCalls.slice(calls).some(([name]) => name === "play"), JSON.stringify(scCalls.slice(calls)));
  } else {
    own.window.onSpotifyIframeApiReady(ctx.spotifyApi);
    await wait();
    const last = spotifies.at(-1);
    last.on.ready();
    assert(!last.calls.some((c) => c[0] === "resume" || c[0] === "play"), JSON.stringify(last.calls));
  }
}
console.log("player.html: a pause while a player loads is kept, OK");
