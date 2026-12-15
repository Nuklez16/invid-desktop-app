import { routeRecord } from "./previewEngine";
// Roles and channel permissions, bans, time-outs, several devices at once and
// voice-server notifications, against a real voice server (see voiceServer.ts).

import { expect, test, type Page } from "@playwright/test";
import { channels, connect, person, redeemAdmin, shot, voiceServer, voiceServerAvailable, voiceTestOptions } from "./voiceServer";

const server = voiceServer();
test.skip(!voiceServerAvailable, "No voice server with invid-relay beside this checkout");
test.describe.configure({ mode: "serial" });
test.use({ ...voiceTestOptions, actionTimeout: 20_000 });

const ana = { id: 1, username: "ana" };
const ben = { id: 2, username: "ben" };
const cara = { id: 3, username: "cara" };

const voiceUp = (page: Page) => expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
const channel = (page: Page, name: string) => channels(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });

/** Opens "Manage this server" in the server switcher and picks one item. */
async function manageServer(page: Page, item: string) {
  await page.getByTitle("Switch server").click();
  await page.getByRole("menuitem", { name: item }).click();
}

async function openMenuOf(page: Page, name: string) {
  await person(page, name).click({ button: "right" });
}

async function createTextChannel(page: Page, name: string) {
  await channels(page).getByRole("button", { name: "Create text channel" }).click();
  const create = page.getByRole("dialog", { name: "Create channel" });
  await create.getByLabel("Channel name").fill(name);
  await create.getByRole("button", { name: "Create", exact: true }).click();
  await expect(create).toHaveCount(0);
  await expect(channel(page, name)).toBeVisible();
}

/** Opens a channel's Permissions and sets one key for one target. */
async function setPermission(page: Page, channelName: string, target: string, key: string, setting: "Allow" | "Inherit" | "Deny") {
  await channel(page, channelName).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Permissions" }).click();
  const dialog = page.getByRole("dialog", { name: `Permissions: #${channelName}` });
  await dialog.getByRole("list", { name: "Roles" }).getByRole("button", { name: target, exact: true }).click();
  await dialog.getByRole("radiogroup", { name: key }).getByRole("radio", { name: setting }).check({ force: true });
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog.getByRole("status")).toContainText("Saved");
  return dialog;
}

let anaPage: Page;
let benPage: Page;
let caraPage: Page;

test("roles: create, colour, give, and the name shows in the role's colour", async ({ browser }) => {
  test.setTimeout(120_000);
  anaPage = await server.openApp(browser, ana);
  benPage = await server.openApp(browser, ben);
  caraPage = await server.openApp(browser, cara);
  for (const page of [anaPage, benPage, caraPage]) {
    await connect(page, server.address);
    await voiceUp(page);
  }
  await redeemAdmin(anaPage, server.privilegeKey);

  // Ben, with no role, has no Roles or Bans under Manage this server.
  await benPage.getByTitle("Switch server").click();
  await expect(benPage.getByRole("menuitem", { name: "Connect to a server…" })).toBeVisible();
  await expect(benPage.getByRole("menuitem", { name: "Roles" })).toHaveCount(0);
  await expect(benPage.getByRole("menuitem", { name: "Bans" })).toHaveCount(0);
  await benPage.keyboard.press("Escape");

  // Ana makes a Moderator role: green, listed apart, allowed to kick.
  await manageServer(anaPage, "Roles");
  const roles = anaPage.getByRole("dialog", { name: "Roles" });
  await expect(roles.getByRole("list", { name: "Roles, highest first" })).toContainText("Admin");
  await expect(roles.getByRole("list", { name: "Roles, highest first" })).toContainText("@everyone");
  await roles.getByRole("button", { name: "Create role" }).click();
  const edit = roles.getByRole("form", { name: "Edit New role" });
  await edit.getByLabel("Role name").fill("Moderator");
  await edit.getByRole("button", { name: "Green" }).click();
  await edit.getByRole("switch", { name: /Show apart in the member list/ }).check({ force: true });
  await edit.getByRole("checkbox", { name: /^Kick people/ }).check({ force: true });
  await edit.getByRole("button", { name: "Save changes" }).click();
  await expect(roles.getByRole("list", { name: "Roles, highest first" }).getByRole("button", { name: "Moderator", exact: true })).toBeVisible();
  await expect(roles.getByRole("form", { name: "Edit Moderator" }).getByRole("button", { name: "Save changes" })).toBeDisabled();
  // A second role, to reorder: it goes in just above everyone, below Moderator, and moves up past it.
  await roles.getByRole("button", { name: "Create role" }).click();
  await roles.getByRole("form", { name: "Edit New role" }).getByLabel("Role name").fill("Regular");
  await roles.getByRole("form", { name: "Edit New role" }).getByRole("button", { name: "Save changes" }).click();
  const list = roles.getByRole("list", { name: "Roles, highest first" });
  await expect(list.locator(".vroles__name")).toHaveText(["Admin", "Moderator", "Regular", "@everyone"]);
  await roles.getByRole("button", { name: "Move Regular up" }).click();
  await expect(list.locator(".vroles__name")).toHaveText(["Admin", "Regular", "Moderator", "@everyone"]);
  await roles.getByRole("button", { name: "Move Regular down" }).click();
  await expect(list.locator(".vroles__name")).toHaveText(["Admin", "Moderator", "Regular", "@everyone"]);
  await list.getByRole("button", { name: "Moderator", exact: true }).click();
  await shot(anaPage, "70-voice-roles");
  // Deleting asks first.
  await list.getByRole("button", { name: "Regular", exact: true }).click();
  await roles.getByRole("button", { name: "Delete role" }).click();
  await anaPage.getByRole("dialog", { name: "Delete role" }).getByRole("button", { name: "Delete" }).click();
  await expect(list.locator(".vroles__name")).toHaveText(["Admin", "Moderator", "@everyone"]);
  await roles.getByRole("button", { name: "Close" }).last().click();

  // She gives Ben the role from his menu.
  await openMenuOf(anaPage, "ben");
  await anaPage.getByRole("menuitem", { name: "Roles…" }).click();
  const benRoles = anaPage.getByRole("dialog", { name: "Roles: ben" });
  await benRoles.getByRole("checkbox", { name: "Moderator" }).check({ force: true });
  await expect(benRoles.getByRole("checkbox", { name: "Moderator" })).toBeChecked();
  await shot(anaPage, "71-voice-member-roles");
  await benRoles.getByRole("button", { name: "Done" }).click();

  // Everyone sees Ben's name in green; Ana's in Admin's colour stays default.
  for (const page of [anaPage, caraPage]) {
    await expect(person(page, "ben").locator(".vmember__name")).toHaveCSS("color", "rgb(70, 167, 88)");
  }
  // Client info lists the role.
  await openMenuOf(caraPage, "ben");
  await caraPage.getByRole("menuitem", { name: "Client info" }).click();
  const info = caraPage.getByRole("dialog", { name: "Client info: ben" });
  await expect(info.locator(".vinfo > div").filter({ hasText: "Roles" })).toContainText("Moderator");
  await info.getByRole("button", { name: "Close" }).last().click();

  // Ben can now kick (below him) but has no Ban, and can't act on Ana, an Admin.
  await openMenuOf(benPage, "cara");
  await expect(benPage.getByRole("menuitem", { name: "Kick" })).toBeVisible();
  await expect(benPage.getByRole("menuitem", { name: "Ban" })).toHaveCount(0);
  await benPage.keyboard.press("Escape");
  await openMenuOf(benPage, "ana");
  await expect(benPage.getByRole("menuitem", { name: "Kick" })).toHaveCount(0);
  await benPage.keyboard.press("Escape");
});

test("a hidden channel is gone for those who can't view it, and its messages never reach them", async () => {
  test.setTimeout(90_000);
  // Every frame Cara's app receives, to check nothing about the channel arrives.
  const caraFrames: string[] = [];
  routeRecord(caraPage, frame => { caraFrames.push(frame); return frame; });

  await createTextChannel(anaPage, "staff");
  await expect(channel(caraPage, "staff")).toBeVisible();
  // Only Moderators (and Admins) see it.
  const dialog = await setPermission(anaPage, "staff", "@everyone", "View channel", "Deny");
  await dialog.getByRole("list", { name: "Roles" }).getByRole("button", { name: "Moderator", exact: true }).click();
  await dialog.getByRole("radiogroup", { name: "View channel" }).getByRole("radio", { name: "Allow" }).check({ force: true });
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog.getByRole("status")).toContainText("Saved");
  await shot(anaPage, "72-voice-channel-permissions");
  await dialog.getByRole("button", { name: "Close" }).last().click();

  await expect(channel(caraPage, "staff")).toHaveCount(0);
  await expect(channel(benPage, "staff")).toBeVisible();
  expect(caraFrames.length).toBeGreaterThan(0);
  caraFrames.length = 0;
  await channel(anaPage, "staff").click();
  await anaPage.getByRole("textbox", { name: "Message #staff" }).fill("moderators only: secret plans");
  await anaPage.getByRole("textbox", { name: "Message #staff" }).press("Enter");
  await channel(benPage, "staff").click();
  await expect(benPage.getByRole("log", { name: "staff text chat" })).toContainText("moderators only: secret plans", { timeout: 20_000 });
  // Nothing about the message reached Cara: no message event for that channel at all.
  const messages = caraFrames.map((frame) => JSON.parse(frame) as { event?: string; message?: { channelId?: string } }).filter((frame) => frame.event === "message");
  expect(messages).toHaveLength(0);
  routeRecord(caraPage, frame => frame);
});

test("a read-only channel can't be posted in", async () => {
  test.setTimeout(60_000);
  await createTextChannel(anaPage, "announcements");
  const dialog = await setPermission(anaPage, "announcements", "@everyone", "Send messages", "Deny");
  await dialog.getByRole("button", { name: "Close" }).last().click();
  await channel(caraPage, "announcements").click();
  // The message box gives way to the reason (ChannelComposer uses sendBlockReason).
  await expect(caraPage.getByRole("status").filter({ hasText: "You don't have permission to send messages in #announcements" })).toBeVisible();
  await expect(caraPage.getByRole("textbox", { name: "Message #announcements" })).toBeHidden();
  await shot(caraPage, "73-voice-read-only");
  // Ana, an Admin, still can.
  await channel(anaPage, "announcements").click();
  await anaPage.getByRole("textbox", { name: "Message #announcements" }).fill("Server maintenance at 22:00");
  await anaPage.getByRole("textbox", { name: "Message #announcements" }).press("Enter");
  await expect(caraPage.getByRole("log", { name: "announcements text chat" })).toContainText("Server maintenance at 22:00", { timeout: 20_000 });
});

test("time-outs show on the person and stop them posting until lifted", async () => {
  test.setTimeout(60_000);
  await openMenuOf(anaPage, "cara");
  await anaPage.getByRole("menuitem", { name: "Time out…" }).click();
  await anaPage.getByRole("menuitem", { name: "5 minutes" }).click();
  for (const page of [anaPage, benPage]) await expect(person(page, "cara")).toHaveAccessibleName(/timed out/);
  await shot(anaPage, "74-voice-timeout");

  await channel(caraPage, "Lobby").click();
  const box = caraPage.getByRole("textbox", { name: "Message Lobby" });
  await expect(caraPage.getByRole("status").filter({ hasText: /You're timed out until \d/ })).toBeVisible();
  await expect(box).toBeHidden();

  // Lifting it lets her post again.
  await openMenuOf(anaPage, "cara");
  await anaPage.getByRole("menuitem", { name: /^Time out \(until/ }).click();
  await anaPage.getByRole("menuitem", { name: "Remove time-out" }).click();
  await expect(person(anaPage, "cara")).not.toHaveAccessibleName(/timed out/);
  await expect(box).toBeVisible();
  await box.fill("back again");
  await box.press("Enter");
  await channel(anaPage, "Lobby").click();
  await expect(anaPage.getByRole("log", { name: "Lobby text chat" })).toContainText("back again", { timeout: 20_000 });
});

test("bans: listed with the reason, and unbanned after a confirmation", async ({ browser }) => {
  test.setTimeout(90_000);
  await openMenuOf(anaPage, "cara");
  await anaPage.getByRole("menuitem", { name: "Ban" }).click();
  await anaPage.getByRole("textbox", { name: "Reason (optional)" }).fill("spamming the lobby");
  await anaPage.getByRole("button", { name: "Ban", exact: true }).click();
  await expect(person(anaPage, "cara")).toHaveCount(0);

  const counts: number[] = [];
  routeRecord(anaPage, frame => {
    const event = JSON.parse(frame);
    if (event.event === "bans") counts.push(event.bans.length);
    return frame;
  });
  await manageServer(anaPage, "Bans");
  const bans = anaPage.getByRole("dialog", { name: "Bans" });
  const row = bans.getByRole("list", { name: "Banned people" }).getByRole("listitem").filter({ hasText: "cara" });
  await expect(row).toContainText("spamming the lobby");
  await expect(row).toContainText("by ana");
  await shot(anaPage, "75-voice-bans");
  await row.getByRole("button", { name: "Unban cara" }).click();
  await anaPage.getByRole("dialog", { name: "Unban" }).getByRole("button", { name: "Unban" }).click();
  // Check delivery as well as the visible result.
  await expect.poll(() => counts.at(-1)).toEqual(0);
  routeRecord(anaPage, frame => frame);
  await expect(bans).toContainText("Nobody is banned");
  await bans.getByRole("button", { name: "Close" }).last().click();

  // Cara can come back.
  caraPage = await server.openApp(browser, cara);
  await connect(caraPage, server.address);
  await expect(person(anaPage, "cara")).toBeVisible();
});

test("several devices: both get messages, and voice moves between them", async ({ browser }) => {
  test.setTimeout(150_000);
  // Ben's second computer: same account, its own key store.
  const laptop = await server.openApp(browser, ben, { profile: "ben-laptop" });
  await channel(benPage, "Lobby").click();
  await connect(laptop, server.address);
  // Already in voice on the first computer, so connecting doesn't land in the Lobby;
  // joining it takes voice over from the first.
  await expect(laptop.getByRole("group", { name: "Voice" })).toContainText("Voice is on your other device");
  await expect(laptop.getByRole("status").filter({ hasText: "Voice connected" })).toHaveCount(0);
  await expect(laptop.getByRole("button", { name: "Take voice back" })).toBeVisible();
  await voiceUp(benPage);
  await channel(laptop, "Lobby").dblclick();
  const moveVoice = laptop.getByRole("dialog", { name: "Move voice to this computer?" });
  await expect(moveVoice).toBeVisible();
  await voiceUp(benPage);
  await moveVoice.getByRole("button", { name: "Join here", exact: true }).click();
  await voiceUp(laptop);
  await expect(benPage.getByRole("group", { name: "Voice" })).toContainText("Voice is on your other device", { timeout: 20_000 });
  await shot(benPage, "76-voice-elsewhere");
  // Listed once, as on two devices.
  await expect(person(anaPage, "ben")).toHaveCount(1);
  await openMenuOf(anaPage, "ben");
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  const info = anaPage.getByRole("dialog", { name: "Client info: ben" });
  await expect(info).toContainText("Connected on 2 devices");
  await info.getByRole("button", { name: "Close" }).last().click();

  // A message reaches both.
  await channel(anaPage, "Lobby").click();
  await anaPage.getByRole("textbox", { name: "Message Lobby" }).fill("ben, which computer are you on?");
  await anaPage.getByRole("textbox", { name: "Message Lobby" }).press("Enter");
  for (const page of [benPage, laptop]) {
    await expect(page.getByRole("log", { name: "Lobby text chat" })).toContainText("ben, which computer are you on?", { timeout: 30_000 });
  }

  // Taking voice back moves it to the first computer again.
  await benPage.getByRole("button", { name: "Take voice back" }).click();
  await voiceUp(benPage);
  await expect(laptop.getByRole("group", { name: "Voice" })).toContainText("Voice is on your other device", { timeout: 20_000 });
  await expect(benPage.getByRole("button", { name: "Take voice back" })).toHaveCount(0);
  await closeDevice(laptop);
});

// Stop the page's IPC producer before disposing its browser context. Keep
// device teardown visible as a separate step if a worker stalls.
async function closeDevice(page: Page) {
  await test.step("Close device and release its native session", async () => {
    await page.close();
    await page.context().close();
  }, { timeout: 20_000 });
}

test("a sixth device at once is turned away, and gets in once another leaves", async ({ browser }) => {
  test.setTimeout(180_000);
  // Ben is on his first computer; four more make five.
  const more: Page[] = [];
  for (let n = 2; n <= 5; n++) {
    const page = await server.openApp(browser, ben, { profile: `ben-device-${n}` });
    await connect(page, server.address);
    more.push(page);
  }
  await anaPage.bringToFront();
  await openMenuOf(anaPage, "ben");
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  const info = anaPage.getByRole("dialog", { name: "Client info: ben" });
  await expect(info).toContainText("Connected on 5 devices");
  await info.getByRole("button", { name: "Close" }).last().click();
  await expect(info).toHaveCount(0);

  // The sixth connects, is told why it can't stay, and is not left half-connected.
  const sixth = await server.openApp(browser, ben, { profile: "ben-device-6" });
  await sixth.getByRole("button", { name: "Voice", exact: true }).click();
  await sixth.getByRole("button", { name: "Connect to a server", exact: true }).click();
  const dialog = sixth.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(server.address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(sixth.getByText("You can be connected from up to 5 devices at once. Disconnect one first.").first()).toBeVisible({ timeout: 20_000 });
  await expect(sixth.getByRole("region", { name: "Friday Night Squad" })).toHaveCount(0);
  await shot(sixth, "77-voice-too-many-devices");
  // The other five are untouched.
  for (const page of [benPage, ...more]) await expect(page.getByRole("region", { name: "Friday Night Squad" })).toBeVisible();

  // One leaves; the sixth can now connect.
  await closeDevice(more.pop()!);
  // Client info refreshes while open. Observe the transition without
  // repeatedly opening and closing the dialog while the relay detaches.
  await anaPage.bringToFront();
  await openMenuOf(anaPage, "ben");
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  await expect(info).toContainText("Connected on 4 devices", { timeout: 20_000 });
  await info.getByRole("button", { name: "Close" }).last().click();
  await expect(info).toHaveCount(0);
  // The dialog is still open with the reason; trying again now gets in.
  await sixth.bringToFront();
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(sixth.getByRole("region", { name: "Friday Night Squad" })).toBeVisible({ timeout: 20_000 });
  for (const page of [...more, sixth]) await closeDevice(page);
  await anaPage.bringToFront();
  await openMenuOf(anaPage, "ben");
  await anaPage.getByRole("menuitem", { name: "Client info" }).click();
  await expect(info).toContainText("Connected on 1 device", { timeout: 20_000 });
  await info.getByRole("button", { name: "Close" }).last().click();
  await expect(info).toHaveCount(0);
});

test("a mention notifies with the server and channel, apart from Invid.au", async ({ browser }) => {
  test.setTimeout(90_000);
  // A page that records desktop notifications and never polls Invid.au's unread summary on a timer,
  // so any call to it after loading would have come from the notification.
  const recorded = await server.openApp(browser, ben, {
    init: () => {
      const shown: { title: string; body?: string }[] = [];
      (window as unknown as { __notes: typeof shown }).__notes = shown;
      class Recorder {
        static permission = "granted";
        static requestPermission = async () => "granted";
        onclick: (() => void) | null = null;
        constructor(title: string, options?: { body?: string }) {
          shown.push({ title, body: options?.body });
          (window as unknown as { __lastNote: Recorder }).__lastNote = this;
        }
        close() {}
      }
      Object.defineProperty(window, "Notification", { configurable: true, value: Recorder });
      const every = window.setInterval.bind(window);
      window.setInterval = ((handler: TimerHandler, timeout?: number, ...rest: unknown[]) => (timeout === 20_000 ? 0 : every(handler, timeout, ...rest))) as typeof window.setInterval;
    },
  });
  benPage = recorded;
  await connect(benPage, server.address);
  // #general for the mention; Ben looks at the Lobby, then goes to Messages.
  await createTextChannel(anaPage, "general");
  await channel(benPage, "Lobby").click();
  await benPage.keyboard.press("Control+1");
  // Counted on Ben's page only: Ana's and Cara's pages poll the summary on their own timers.
  let summaryCalls = 0;
  benPage.on("request", (request) => { if (request.url().includes("/unread-summary")) summaryCalls += 1; });

  await channel(anaPage, "general").click();
  const box = anaPage.getByRole("textbox", { name: "Message #general" });
  await box.fill("@ben");
  const option = anaPage.getByRole("option", { name: /ben/ });
  if (await option.count()) await option.first().click();
  else await box.fill(`<@${ben.id}>`);
  await box.pressSequentially(" ready for the raid?");
  await box.press("Enter");

  await expect.poll(() => benPage.evaluate(() => (window as unknown as { __notes: { title: string; body?: string }[] }).__notes), { timeout: 30_000 })
    .toContainEqual({ title: "Friday Night Squad · #general", body: "ana: @ben ready for the raid?" });
  // The Voice button shows the mention, apart from the Messages and bell badges.
  await expect(benPage.getByRole("button", { name: "Voice", exact: true }).locator(".tool__badge")).toHaveText("1");
  await shot(benPage, "77-voice-mention-badge");
  await benPage.waitForTimeout(1_000);
  expect(summaryCalls).toBe(0);

  // Clicking it opens Voice mode at the channel.
  await benPage.evaluate(() => (window as unknown as { __lastNote: { onclick: () => void } }).__lastNote.onclick());
  await expect(benPage.getByRole("button", { name: "Voice", exact: true })).toHaveAttribute("aria-current", "page");
  await expect(channel(benPage, "general")).toHaveAttribute("aria-current", "true");
});

test("pokes: a note pops up wherever Ben is, he pokes back, and Poke people is a role permission", async () => {
  test.setTimeout(90_000);
  // Ben is in Messages mode: the poke shows there as well.
  await openMenuOf(anaPage, "ben");
  await anaPage.getByRole("menuitem", { name: "Poke…" }).click();
  const ask = anaPage.getByRole("dialog", { name: "Poke ben" });
  await ask.getByLabel("Note (optional)").fill("raid in 5, get on");
  await ask.getByRole("button", { name: "Poke", exact: true }).click();
  await expect(ask).toHaveCount(0);
  const popup = benPage.getByRole("dialog", { name: "ana poked you" });
  await expect(popup).toContainText("raid in 5, get on", { timeout: 20_000 });
  await shot(benPage, "78-voice-poke");

  // Poke back: a plain poke, which Ana sees.
  await popup.getByRole("button", { name: "Poke ana back" }).click();
  await expect(popup.getByRole("button", { name: "Poke ana back" })).toHaveText("Poked");
  const back = anaPage.getByRole("dialog", { name: "ben poked you" });
  await expect(back).toContainText("Poked you", { timeout: 20_000 });
  await back.getByRole("button", { name: "Close" }).last().click();
  await expect(back).toHaveCount(0);
  await popup.getByRole("button", { name: "Close" }).last().click();
  await expect(popup).toHaveCount(0);

  // Ana takes Poke people from @everyone: Ben no longer has Poke…; Ana, an Admin, keeps it.
  await manageServer(anaPage, "Roles");
  const roles = anaPage.getByRole("dialog", { name: "Roles" });
  await roles.getByRole("list", { name: "Roles, highest first" }).getByRole("button", { name: /@everyone/ }).click();
  const edit = roles.getByRole("form", { name: "Edit @everyone" });
  await expect(edit.getByRole("checkbox", { name: /^Poke people/ })).toBeChecked();
  await edit.getByRole("checkbox", { name: /^Poke people/ }).uncheck({ force: true });
  await edit.getByRole("button", { name: "Save changes" }).click();
  await expect(edit.getByRole("button", { name: "Save changes" })).toBeDisabled();
  await roles.getByRole("button", { name: "Close" }).last().click();
  await benPage.getByRole("button", { name: "Voice", exact: true }).click();
  await expect(async () => {
    await openMenuOf(benPage, "ana");
    try {
      await expect(benPage.getByRole("menuitem", { name: "Client info" })).toBeVisible({ timeout: 1_000 });
      await expect(benPage.getByRole("menuitem", { name: "Poke…" })).toHaveCount(0, { timeout: 1_000 });
    } finally {
      await benPage.keyboard.press("Escape");
    }
  }).toPass({ timeout: 15_000 });
  await openMenuOf(anaPage, "ben");
  await expect(anaPage.getByRole("menuitem", { name: "Poke…" })).toBeVisible();
  await anaPage.keyboard.press("Escape");
});
