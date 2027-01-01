// The headless core (invid-core without its desktop feature) between two
// clients through the native server: profiles sealed with key files, with no
// keyring, session bus, display or sound to be had. Needs no Secret Service
// session, and has none:
//   cargo build -p invid-core --no-default-features --example headless_probe
//   node native/core/tests/headless.mjs <invid-control> <headless_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node headless.mjs <invid-control> <headless_probe>");

// As on a bare server.
for (const name of ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "DISPLAY", "WAYLAND_DISPLAY"]) delete process.env[name];
await run({ program, probe, permission: "server.manage", texts: ["notes"], steps: [
  ["Connected", "Two clients made key files and devices, and signed in"],
  ["Talked", "Sealed messages were read and verified both ways"],
  ["No voice", "Voice was refused, as there is none in this build"],
  ["Came back", "The next start read the messages with the keys it had kept"],
] });
console.log("Headless core checks passed");
