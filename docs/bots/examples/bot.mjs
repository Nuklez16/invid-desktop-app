// A bot that answers /ping and /roll sides:<integer>, through invid-bot.
// Node 22 or later, nothing to install:
//   INVID_BOT_KEY_FILE=/var/lib/invid-bot/api-key node bot.mjs
import { randomInt } from "node:crypto";
import { readFileSync } from "node:fs";

const at = process.env.INVID_BOT_URL ?? "http://127.0.0.1:7087";
const key = readFileSync(process.env.INVID_BOT_KEY_FILE ?? "api-key", "utf8").trim();
const headers = { Authorization: `Bearer ${key}` };

async function api(method, path, body) {
  const answer = await fetch(`${at}/v1${path}`, { method, headers, body: body && JSON.stringify(body) });
  const text = await answer.text();
  if (!answer.ok) throw new Error(`${method} ${path}: ${answer.status} ${text}`);
  return text && JSON.parse(text);
}

const commands = [
  { name: "ping", description: "Checks that the bot is there" },
  {
    name: "roll",
    description: "Rolls a die",
    options: [{ name: "sides", description: "How many sides, 2 to 1000", type: "integer", required: true }],
  },
];

function answer({ name, args, outdated }) {
  if (outdated) return "That command has changed. Choose it again.";
  if (name === "ping") return "Pong!";
  const sides = args.sides.value;
  if (sides < 2 || sides > 1000) return "A die has 2 to 1000 sides.";
  return `You rolled **${randomInt(1, sides + 1)}**.`;
}

async function handle({ type, data }) {
  if (type === "READY") {
    // The same list again changes nothing on the server.
    await api("PUT", "/commands", commands);
    console.log(`Ready as ${data.self.name}`);
  } else if (type === "COMMAND") {
    const reply = { content: answer(data), reply_to: data.message };
    await api("POST", `/channels/${encodeURIComponent(data.channel)}/messages`, reply);
  }
}

const events = new WebSocket(`${at.replace("http", "ws")}/v1/events`, { headers });
events.onmessage = ({ data }) => handle(JSON.parse(data)).catch(error => console.error(error.message));
events.onclose = ({ code, reason }) => {
  // Have systemd or another program start this again.
  console.error(`The events ended: ${code} ${reason}`);
  process.exitCode = 1;
};
