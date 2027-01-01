// invid-bot itself, through the whole native server (Voice Server 1.14.0 or
// later): a person makes a bot, the helper signs in with its token and a key
// file, and local programs use its API. Run like native/core/tests/bot.mjs, in
// a disposable Secret Service session:
//   node native/bot/tests/helper.mjs <invid-voice> <helper_probe> <invid-bot>
// With a probe built with --no-default-features it needs no such session.
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { once } from "node:events";
import { chmodSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { run } from "../../core/tests/kit.mjs";

const [, , program, probe, helper] = process.argv;
assert(program && probe && helper, "usage: node helper.mjs <invid-voice> <helper_probe> <invid-bot>");

const dir = mkdtempSync(join(tmpdir(), "invid-bot-"));
const state = join(dir, "state"), tokenFile = join(dir, "token");
const children = [], secrets = [];
let log = "", bot, port, key, events, example;

/** Starts the helper, which logs all it ever does. */
function start(server, ...more) {
  const child = spawn(resolve(helper), ["--server", `127.0.0.1:${server.port}`, "--state", state, "--token-file", tokenFile,
    "--port", String(port), "--verbose", ...more], { stdio: ["ignore", "ignore", "pipe"], env: { PATH: process.env.PATH } });
  children.push(child);
  child.said = "";
  child.stderr.on("data", text => { child.said += text; log += text; });
  child.end = once(child, "close").then(([code]) => code);
  return child;
}
async function within(work, seconds, what) {
  const result = await Promise.race([work, sleep(seconds * 1000, sleep, { ref: false })]);
  assert(result !== sleep, `${what} took too long\n${log}`);
  return result;
}
const ends = (child, code) => within(child.end, 30, "the end").then(got => assert.equal(got, code, child.said));

/** A request as any program makes one. */
function raw(method, path, headers = {}, body) {
  return new Promise((done, fail) => {
    const req = request({ host: "127.0.0.1", port, method, path: `/v1${path}`, headers, agent: false }, res => {
      let text = "";
      res.on("data", chunk => { text += chunk; });
      res.on("end", () => done({ status: res.statusCode, headers: res.headers, body: text && JSON.parse(text) }));
    }).on("error", fail);
    req.end(body && JSON.stringify(body));
  });
}
/** A request whose client goes away as soon as it is sent. */
async function leave(method, path, body) {
  const text = JSON.stringify(body), socket = connect(port, "127.0.0.1");
  socket.on("error", () => {});
  await new Promise(done => socket.write(`${method} /v1${path} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nAuthorization: Bearer ${key}\r\nContent-Length: ${text.length}\r\n\r\n${text}`, done));
  socket.destroy();
}
const ask = (method, path, body) => raw(method, path, { Authorization: `Bearer ${key}` }, body);
async function good(method, path, body) {
  let answer = await ask(method, path, body);
  // The server's limit on messages, which this script is faster than.
  if (answer.status === 429) {
    await sleep(answer.body.error.retry_after * 1000);
    answer = await ask(method, path, body);
  }
  assert(answer.status < 300, `${method} ${path}: ${answer.status} ${JSON.stringify(answer.body)}\n${log}`);
  return answer.body;
}

/** The events, each checked to be the next. */
async function listen() {
  const socket = new WebSocket(`ws://127.0.0.1:${port}/v1/events`, { headers: { Authorization: `Bearer ${key}` } });
  const all = { list: [], end: null, wake: () => {} };
  socket.onmessage = ({ data }) => {
    const event = JSON.parse(data), last = all.list.at(-1);
    if (last && event.seq !== last.seq + 1) all.gap = [last, event];
    all.list.push(event);
    all.wake();
  };
  socket.onclose = ({ code, reason }) => { all.end = { code, reason }; all.wake(); };
  all.until = (found, what) => within((async () => {
    for (;;) {
      assert.equal(all.gap, undefined);
      const got = found(all);
      if (got) return got;
      await new Promise(done => { all.wake = done; });
    }
  })(), 60, what);
  all.next = (type, matches = () => true) => all.until(({ list }) => list.find(e => e.type === type && matches(e.data)), type);
  all.close = () => all.until(({ end }) => end, "the close");
  const first = await all.until(({ list, end }) => list[0] ?? end, "READY");
  assert.equal(first.type, "READY", JSON.stringify(first));
  return all;
}

const write = token => {
  secrets.push(token);
  writeFileSync(tokenFile, `${token}\n`, { mode: 0o600 });
};
const connected = async () => {
  for (let n = 0; n < 300; n++) {
    const answer = await ask("GET", "/health").catch(() => null);
    if (answer?.status === 200) return answer.body;
    assert(bot.exitCode === null, bot.said);
    await sleep(100);
  }
  assert.fail(`not connected\n${log}`);
};

/** Whom the server says a message mentions. */
function mentioned(server, id) {
  const db = new DatabaseSync(server.db, { readOnly: true });
  try { return JSON.parse(db.prepare("SELECT mentions FROM messages WHERE id=?").get(id).mentions); } finally { db.close(); }
}

const steps = [
  ["Start", async (server, token) => {
    port = await server.freePort();
    write(token);
    // Nobody has said that this certificate is the server's.
    const shown = new X509Certificate(readFileSync(server.cert)).fingerprint256;
    const wary = start(server);
    await ends(wary, 5);
    assert(wary.said.includes(shown), wary.said);
    const other = start(server, "--fingerprint", shown.replace(/^../, x => x === "00" ? "01" : "00"));
    await ends(other, 5);
    assert.match(other.said, /isn't the one given/);
    chmodSync(tokenFile, 0o644);
    await ends(start(server, "--fingerprint", shown), 2);
    chmodSync(tokenFile, 0o600);

    // Nor is it trusted on first use where a public one came before it.
    const seen = join(state, "public-certificate");
    writeFileSync(seen, "");
    await ends(start(server, "--trust-first-use"), 5);
    rmSync(seen);

    bot = start(server, "--trust-first-use");
    for (let n = 0; !bot.said.includes("listening on"); n++) { assert(n < 100, bot.said); await sleep(100); }
    const file = join(state, "api-key");
    assert.equal(statSync(file).mode & 0o777, 0o600);
    key = readFileSync(file, "utf8").trim();
    secrets.push(key);
    const health = await connected();
    assert.deepEqual([health.messages_lost, health.lost, health.clients, health.disconnected_since], [0, { full: 0, keys: 0, late: 0 }, 0, null]);
    assert(bot.said.includes(shown));

    // The same folder serves one at a time.
    const second = start(server);
    await ends(second, 6);
    assert.match(second.said, /Another invid-bot/);

    assert.equal((await raw("GET", "/self")).status, 401);
    const wrong = await raw("GET", "/self", { Authorization: `Bearer ${"A".repeat(43)}` });
    assert.deepEqual([wrong.status, wrong.body.error.code], [401, "unauthorized"]);
    for (const more of [{ Origin: "http://127.0.0.1" }, { Host: "evil.example" }]) {
      assert.equal((await raw("GET", "/self", { Authorization: `Bearer ${key}`, ...more })).status, 403);
    }

    events = await listen();
    assert.equal(events.list[0].data.self.name, "Dice");
    const commands = [{ name: "ping", description: "Is it there?" }];
    await good("PUT", "/commands", commands);
    await good("PUT", "/commands", commands);
    const bad = await ask("PUT", "/commands", [{ name: "No spaces", description: "x" }]);
    assert.equal(bad.status, 422);
    assert.deepEqual((await good("GET", "/channels")).filter(c => c.kind === "text").map(c => c.name).sort(), ["news", "talk"]);
    assert.deepEqual((await good("GET", "/members")).map(m => m.kind).sort(), ["bot", "person", "person", "person"]);
  }],
  ["Answer", async (_, said) => {
    const [id, channel] = said.split(" ");
    const { data } = await events.next("COMMAND");
    assert.deepEqual([data.message, data.channel, data.name, data.args, data.outdated], [Number(id), channel, "ping", {}, false]);
    assert.deepEqual(data.author.kind, "person");
    // The first device it saw of them, just now.
    assert(Math.abs(Date.now() - data.sent_at) < 60_000 && data.device && Date.now() - data.device_first_seen < 60_000);
    assert.deepEqual([data.device_added, data.device_new], [false, true]);
    const content = "Pong, [as asked](https://example.com/)";
    const sent = await good("POST", `/channels/${channel}/messages`, { content, reply_to: data.message });
    assert(sent.id > data.message);
    return content;
  }],
  ["Look-alike", async (_, id) => {
    const { data } = await events.next("MESSAGE_CREATE", m => m.id === Number(id));
    assert.deepEqual([data.content, data.command], ["/ping", null]);
    assert.equal(events.list.filter(e => e.type === "COMMAND").length, 1);
  }],
  ["Reworded", async (_, id) => {
    const { data } = await events.next("MESSAGE_UPDATE", m => m.id === Number(id) && m.edited);
    assert.deepEqual([data.content, data.state, data.command], ["/ping again", "ok", null]);
    assert.equal(events.list.filter(e => e.type === "COMMAND").length, 1);
  }],
  ["Change", async (server, said) => {
    const [id, channel] = said.split(" ");
    const ana = (await events.next("COMMAND")).data.author.id;
    const sent = await good("POST", `/channels/${channel}/messages`, { content: "first" });
    await good("PATCH", `/channels/${channel}/messages/${sent.id}`, { content: "second" });
    const doomed = await good("POST", `/channels/${channel}/messages`, { content: "doomed" });
    await good("DELETE", `/channels/${channel}/messages/${doomed.id}`);
    await events.next("MESSAGE_DELETE", m => m.id === doomed.id);
    assert.equal((await ask("DELETE", `/channels/${channel}/messages/${id}`)).status, 403);
    assert.equal((await ask("PATCH", `/channels/${channel}/messages/${id}`, { content: "mine now" })).status, 403);
    await good("PUT", `/channels/${channel}/messages/${id}/reactions/${encodeURIComponent("👍")}`);
    const { data } = await events.next("MESSAGE_UPDATE", m => m.id === Number(id) && m.reactions.length);
    assert.deepEqual([data.content, data.reactions[0].emoji, data.reactions[0].me], ["react to this", "👍", true]);
    const page = await good("GET", `/channels/${channel}/messages?limit=2`);
    assert.deepEqual(page.map(m => m.content), ["react to this", "second"]);
    const before = await good("GET", `/channels/${channel}/messages?before=${id}&limit=100`);
    assert.deepEqual(before.map(m => [m.content, m.state]),
      [["/ping again", "ok"], ["Pong, [as asked](https://example.com/)", "ok"], ["/ping", "ok"]]);
    assert.equal((await good("GET", `/channels/${channel}/messages/${sent.id}`)).edited, true);
    assert.equal((await ask("GET", "/channels/nowhere/messages")).status, 404);
    // Everyone and roles are mentioned only when asked for, people always.
    const calls = `@everyone @here <@&${server.role}> <@${ana}>`;
    const { id: quiet } = await good("POST", `/channels/${channel}/messages`, { content: calls });
    assert.deepEqual(mentioned(server, quiet), { users: [ana], roles: [], everyone: false, here: false });
    const loud = { content: calls, allowed_mentions: { everyone: true, roles: [server.role] } };
    assert.equal((await ask("POST", `/channels/${channel}/messages`, loud)).status, 403);
    await good("DELETE", `/channels/${channel}/messages/${quiet}`);
    // Changed the moment it is sent, in the channel that is open.
    await good("GET", `/channels/${channel}/messages?limit=1`);
    for (let n = 0; n < 2; n++) {
      const quick = await good("POST", `/channels/${channel}/messages`, { content: "quick" });
      await good("PATCH", `/channels/${channel}/messages/${quick.id}`, { content: "quicker" });
      await good("DELETE", `/channels/${channel}/messages/${quick.id}`);
    }
    return "second";
  }],
  ["Edited", async (_, said) => {
    const [id, channel] = said.split(" ");
    const { data } = await events.next("MESSAGE_UPDATE", m => m.id === Number(id));
    assert.deepEqual([data.channel, data.content, data.state, data.edited], [channel, "after", "ok", true]);
  }],
  ["Deleted", async (_, said) => {
    const [id, channel] = said.split(" ");
    const { data } = await events.next("MESSAGE_DELETE", m => m.id === Number(id));
    assert.deepEqual(data, { id: Number(id), channel });
  }],
  ["Thread", async (_, said) => {
    const [id, channel] = said.split(" ");
    await events.next("MESSAGE_CREATE", m => m.id === Number(id) && m.channel === channel);
    const sent = await good("POST", `/channels/${channel}/messages`, { content: "a reply", reply_to: Number(id) });
    await good("PATCH", `/channels/${channel}/messages/${sent.id}`, { content: "a better reply" });
    return "a better reply";
  }],
  ["Powerless", async (_, user) => {
    assert.equal((await ask("POST", `/members/${user}/kick`)).status, 403);
    assert.equal((await ask("PUT", `/bans/${user}`)).status, 403);
    assert.equal((await ask("GET", "/bans")).status, 403);
  }],
  ["Moderate", async (server, said) => {
    const [user, role] = said.split(" ");
    const [news] = server.texts;
    const { id: loud } = await good("POST", `/channels/${news}/messages`,
      { content: `@everyone <@&${role}>`, allowed_mentions: { everyone: true, roles: [role] } });
    assert.deepEqual(mentioned(server, loud), { users: [], roles: [role], everyone: true, here: false });
    await good("PATCH", `/channels/${news}/messages/${loud}`, { content: `@everyone <@&${role}>` });
    assert.equal(mentioned(server, loud), null);
    await good("DELETE", `/channels/${news}/messages/${loud}`);
    const me = (await good("GET", "/self")).id;
    const itself = await ask("POST", `/members/${me}/kick`);
    assert.deepEqual([itself.status, itself.body.error.code], [422, "is_a_bot"]);
    const roles = async () => (await good("GET", `/members/${user}`)).roles;
    assert.deepEqual(await roles(), [role]);
    await good("DELETE", `/members/${user}/roles/${role}`);
    assert.deepEqual(await roles(), []);
    await good("PUT", `/members/${user}/roles/${role}`);
    assert.deepEqual(await roles(), [role]);
    await good("PUT", `/members/${user}/timeout`, { minutes: 5 });
    await events.next("MEMBER_UPDATE", m => m.id === Number(user) && m.timeout_until);
    await good("PUT", `/members/${user}/timeout`, { minutes: 0 });
    await good("PUT", `/members/${user}/nickname`, { nickname: "Sammy" });
    await events.next("MEMBER_UPDATE", m => m.id === Number(user) && m.name === "Sammy");
    assert.deepEqual(await good("GET", "/bans"), []);
    // A client that is gone before its answer: the change is made, and the
    // answer isn't taken for the next request's.
    await leave("PUT", `/members/${user}/nickname`, { nickname: "Sam the Second" });
    const next = await ask("DELETE", "/bans/987654");
    assert.notEqual(next.status, 204, JSON.stringify(next));
    await events.next("MEMBER_UPDATE", m => m.id === Number(user) && m.name === "Sam the Second");
    // Several at once each get their own.
    const several = await Promise.all([
      ask("PUT", `/members/${user}/timeout`, { minutes: 5 }), ask("DELETE", "/bans/987654"),
      ask("POST", "/members/987654/kick"), ask("PUT", `/members/${user}/roles/nothing`),
      ask("PUT", `/members/${user}/nickname`, { nickname: "Sammy" }), ask("GET", "/bans")]);
    assert.deepEqual(several.map(a => a.status), [204, next.status, 404, 404, 204, 200], JSON.stringify(several));
    await good("PUT", `/members/${user}/timeout`, { minutes: 0 });
    await good("POST", `/members/${user}/kick`, { reason: "rude" });
    await events.next("MEMBER_UPDATE", m => m.id === Number(user) && !m.online);
    assert.equal((await ask("POST", `/members/${user}/kick`)).status, 404);
  }],
  ["Restart the server", async server => {
    await server.restart(() => {});
    await events.next("CONNECTION", c => !c.connected);
    const away = await ask("GET", "/health");
    if (away.status === 503) assert(Date.now() - away.body.disconnected_since < 60_000, JSON.stringify(away.body));
    await events.next("CONNECTION", c => c.connected);
    await connected();
  }],
  ["Back", async server => {
    await events.next("MESSAGE_CREATE", m => m.content === "back again");
    // Asked to stop, and started again on the device it had.
    bot.kill("SIGTERM");
    assert.equal((await events.close()).code, 1001);
    await ends(bot, 0);
    bot = start(server, "--fingerprint", new X509Certificate(readFileSync(server.cert)).fingerprint256);
    await connected();
  }],
  ...["node", "python"].flatMap(name => [
    ["Run", async (_, which) => {
      assert.equal(which, name);
      const [command, file] = name === "node" ? [process.execPath, "bot.mjs"] : ["python3", "bot.py"];
      example = spawn(command, [join(import.meta.dirname, "../../../docs/bots/examples", file)], {
        stdio: ["ignore", "pipe", "inherit"],
        env: { PATH: process.env.PATH, INVID_BOT_URL: `http://127.0.0.1:${port}`, INVID_BOT_KEY_FILE: join(state, "api-key") } });
      children.push(example);
      const [said] = await within(once(example.stdout, "data"), 30, `the ${name} example`);
      assert.equal(String(said).trim(), "Ready as Dice");
      // The person's app gets the commands a moment later.
      await sleep(1000);
    }],
    ["End", async () => {
      example.kill();
      await once(example, "exit");
    }],
  ]),
  ["Replaced", async server => {
    // The first token is over by now; whoever listened from the start hears.
    await ends(bot, 3);
    await ends(start(server), 3);
  }],
  ["Again", async (server, token) => {
    write(token);
    bot = start(server);
    await connected();
    // Nobody reads its log any more, and it goes on.
    const deaf = await good("GET", "/self");
    bot.stderr.destroy();
    for (let n = 0; n < 3; n++) assert.deepEqual(await good("GET", "/self"), deaf);
    events = await listen();
  }],
  ["Gone", async server => {
    await events.next("BOT_DELETED");
    assert.equal((await events.close()).code, 4004);
    await ends(bot, 4);
    // The server comes back with another certificate, which isn't taken now.
    const cert = readFileSync(server.cert, "utf8");
    await server.restart(() => { for (const end of ["crt", "key"]) rmSync(server.cert.replace(/crt$/, end)); });
    assert.notEqual(readFileSync(server.cert, "utf8"), cert);
    const wary = start(server, "--trust-first-use");
    await ends(wary, 5);
    assert.match(wary.said, /isn't the one that was trusted/);
    for (const secret of secrets) assert(!log.includes(secret), "a secret was logged");
    for (const said of ["react to this", "a better reply", "in the thread"]) assert(!log.includes(said), "a message was logged");
  }],
];

try {
  await run({ program, probe, permission: "channel.manage", texts: ["news", "talk"], whole: true, steps });
} catch (error) {
  console.error(log);
  throw error;
} finally {
  for (const child of children) if (child.exitCode === null && child.signalCode === null) child.kill();
  rmSync(dir, { recursive: true, force: true });
}
console.log("Bot helper checks passed");
