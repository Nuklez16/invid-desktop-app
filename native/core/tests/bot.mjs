// Bots and slash commands (features bot and command) through the whole native
// server (Voice Server 1.14.0 or later): two native desktop cores and a bot
// that signs in with its token, from a profile sealed with a key file. They
// talk through the live MLS group. Run like community.mjs, in a disposable
// Secret Service session:
//   node native/core/tests/bot.mjs <invid-voice> <bot_probe>
// With a probe built with --no-default-features it needs no such session.
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node bot.mjs <invid-voice> <bot_probe>");

/** Marks an ordinary message as a command, and a command as another. */
async function flags(server, which) {
  const [plain, command] = which.split(" ").map(Number);
  await server.restart(db => {
    const flag = id => db.prepare("SELECT command FROM messages WHERE id=?").get(id).command;
    assert.equal(flag(plain), null);
    const asked = flag(command);
    assert.equal(JSON.parse(asked).name, "roll");
    db.prepare("UPDATE messages SET command=? WHERE id=?").run(asked, plain);
    db.prepare("UPDATE messages SET command=? WHERE id=?").run(asked.replace("roll", "ban"), command);
  });
}

await run({ program, probe, permission: "server.manage", texts: ["news", "talk"], whole: true, steps: [
  ["Made", "Someone with server.manage made a bot and was told its token"],
  ["Let everyone write fast", async server => server.set("spamMessages", 500)],
  ["Signed in", "The bot signed in with its token on a device of its own; a wrong token was refused"],
  ["Talked", "Messages went both ways through the live group, in channels the bot had not opened"],
  ["No voice", "Voice was refused to the bot"],
  ["Commanded", "The bot's command arrived with its typed arguments, verified, and was answered"],
  ["Look-alikes", "The same words by hand, and an edit, asked nothing"],
  ["Change the flags", flags],
  ["Came back", "Commands the server marked by itself, or as others, were shown as plain text"],
  ["Shut out", "A role above its holder's ended the bot's token, and the Admin was told"],
  ["Renewed", "A new token brought it back on the same device, and the next ended that one"],
  ["Deleted", "A command was taken while the bot was away, and deleting it ended its session"],
] });
console.log("Bot checks passed");
