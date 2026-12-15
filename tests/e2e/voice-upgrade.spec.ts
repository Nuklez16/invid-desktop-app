// Linux package compatibility. The service installer and signed rollback
// are exercised independently by the server repository's systemd rehearsal.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { expect, test } from "@playwright/test";
import { connect, voiceServer, voiceTestOptions } from "./voiceServer";

const legacyPackage = process.env.INVID_LEGACY_PACKAGE;
const nativeCandidate = process.env.INVID_NATIVE_CANDIDATE;
test.skip(!legacyPackage && !nativeCandidate, "Set a legacy package or a native candidate binary");
test.use(voiceTestOptions);
const server = voiceServer({ legacyPackage, nativeCandidate });

function identity() {
  const db = new DatabaseSync(join(server.dataDir, "voice.db"), { readOnly: true });
  try {
    const devices = db.prepare("SELECT device_id, user_id, bundle FROM devices ORDER BY device_id").all();
    expect(devices).toHaveLength(2);
    const id = db.prepare("SELECT value FROM settings WHERE key='serverId'").get()?.value;
    expect(id).toBeTruthy();
    return createHash("sha256").update(JSON.stringify([id, devices]))
      .update(readFileSync(join(server.dataDir, "tls/self-signed.crt"))).digest("hex");
  } finally { db.close(); }
}

test("a returning device decrypts its previous message and picture after the server upgrade", async ({ browser, request }) => {
  test.setTimeout(120_000);
  async function version() {
    const response = await request.get(server.panel + "/api/state");
    expect(response.ok()).toBe(true);
    return (await response.json()).version;
  }
  const target = nativeCandidate
    ? execFileSync(resolve(nativeCandidate), ["--version"], { encoding: "utf8" }).trim()
    : "1.0.0";
  if (nativeCandidate) expect(target).toMatch(/^1\.1\.0(?:-dev)?$/);
  expect(await version()).toBe(nativeCandidate ? "1.0.0" : "0.5.4");
  const recipient = { id: 2, username: "ben" };
  const ana = await server.openApp(browser, { id: 1, username: "ana" });
  const ben = await server.openApp(browser, recipient);
  await connect(ana, server.address);
  await connect(ben, server.address);
  const png = await ana.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 32;
    canvas.height = 18;
    canvas.getContext("2d")!.fillRect(0, 0, 32, 18);
    return canvas.toDataURL().split(",")[1];
  });
  await ana.getByLabel("Choose images, videos or sounds").setInputFiles({
    name: "bridge.png", mimeType: "image/png", buffer: Buffer.from(png, "base64"),
  });
  await expect(ana.getByRole("list", { name: "Attachments" }).locator("li.is-ready")).toHaveCount(1);
  const box = ana.getByRole("textbox", { name: "Message Lobby" });
  await box.fill("bridge archive sample");
  await box.press("Enter");
  async function verify(page: typeof ben) {
    const chat = page.getByRole("log", { name: "Lobby text chat" });
    await expect(chat).toContainText("bridge archive sample", { timeout: 15_000 });
    const image = chat.getByRole("img", { name: "bridge.png" });
    await expect(image).toHaveAttribute("src", /^blob:/);
    await expect.poll(() => image.evaluate((el: HTMLImageElement) => el.naturalWidth)).toBe(32);
  }
  await verify(ben);
  const original = identity();
  await ana.close();
  await ben.close();
  await server.restartOnCandidate();
  expect(await version()).toBe(target);
  expect(identity()).toBe(original);
  const returned = await server.openApp(browser, recipient);
  await connect(returned, server.address);
  await verify(returned);
  expect(identity()).toBe(original);
});
