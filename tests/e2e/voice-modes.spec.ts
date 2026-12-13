// What the Modes redesign added to Voice mode, against a real voice server
// (see voiceServer.ts): categories, reordering channels, Channel info with a
// description, user limits, the server log's options, the Files dialog's
// upload rows, removing saved servers, the voice bar's options menu and the
// screen share popover (with the system picker and with the in-app picker
// fed by the capture test seam), and a server without the new features.
// Each test opens its own windows, so any one runs alone with -g.

import { expect, request as httpClient, test, type APIRequestContext, type Browser, type Locator, type Page } from "@playwright/test";
import { channels, person, redeemAdmin, shot, voiceServer, voiceServerAvailable, voiceTestOptions, type TestUser } from "./voiceServer";

const SERVER = "Modes Server";
const server = voiceServer({ name: SERVER });
test.skip(!voiceServerAvailable, "No voice server with livekit-server beside this checkout");
test.use(voiceTestOptions);

const ana = { id: 1, username: "ana" };
const ben = { id: 2, username: "ben" };
const cara = { id: 3, username: "cara" };

/** A 1×1 PNG, served for the description's picture. */
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");

const voiceUp = (page: Page) => expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
const channel = (page: Page, name: string) => channels(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });
/** A channel's block in the sidebar: its row and the people in it. */
const block = (page: Page, name: string) => channels(page).locator(".channel", { has: page.getByRole("button", { name: new RegExp(`^${name}\\b`) }).and(page.locator(".channel__row")) });
const categoryToggle = (page: Page, name: string) => channels(page).getByRole("button", { name, exact: true });
/** A category's heading and the channels listed under it. */
const categoryBlock = (page: Page, name: string) => channels(page).locator(".vcategory", { has: page.getByRole("button", { name, exact: true }).and(page.locator(".vcategory__toggle")) });
const toasts = (page: Page, text: string) => page.getByRole("status").filter({ hasText: text });
const voiceBar = (page: Page) => page.getByRole("group", { name: "Voice" });

/** The server's web panel, signed in (set up the first time). */
async function panel(): Promise<APIRequestContext> {
  const api = await httpClient.newContext({ baseURL: server.panel });
  const setup = await api.post("/api/setup", { data: { code: server.setupCode, password: "panel-password-1" } });
  if (!setup.ok()) expect((await api.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  return api;
}

/** Makes a channel from the panel; returns its id. */
async function makeChannel(name: string, kind: "text" | "voice", extra: Record<string, unknown> = {}): Promise<string> {
  const api = await panel();
  const made = await api.post("/api/channels", { data: { name, kind, ...extra } });
  expect(made.ok(), await made.text()).toBe(true);
  const { channel: created } = await made.json() as { channel: { id: string } };
  await api.dispose();
  return created.id;
}

/** Makes a category from the panel; returns its id. */
async function makeCategory(name: string, icon = "folder"): Promise<string> {
  const api = await panel();
  const made = await api.post("/api/categories", { data: { name, icon } });
  expect(made.ok(), await made.text()).toBe(true);
  const { category } = await made.json() as { category: { id: string } };
  await api.dispose();
  return category.id;
}

/** Voice mode, then this server by address from the switcher (which works with or without saved servers). */
async function connectTo(page: Page) {
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await page.getByTitle("Switch server").click();
  await page.getByRole("menuitem", { name: "Connect to a server…" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(server.address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("region", { name: SERVER })).toBeVisible();
}

/** Opens the app as `user`, connected and in voice (the Lobby, the default channel). */
async function online(browser: Browser, user: TestUser, init?: () => void): Promise<Page> {
  const page = await server.openApp(browser, user, init ? { init } : {});
  await connectTo(page);
  await voiceUp(page);
  return page;
}

/** Ana, an admin: the first test to run redeems the privilege key; she stays an admin on the server. */
async function admin(browser: Browser, init?: () => void): Promise<Page> {
  const page = await online(browser, ana, init);
  await page.getByTitle("Switch server").click();
  await expect(page.getByRole("menu", { name: "Voice servers" })).toBeVisible();
  const needsKey = await page.getByRole("menuitem", { name: "Use privilege key" }).count();
  await page.getByTitle("Switch server").click();
  await expect(page.getByRole("menu", { name: "Voice servers" })).toHaveCount(0);
  if (needsKey) await redeemAdmin(page, server.privilegeKey);
  await expect(channels(page).getByRole("button", { name: "Create text channel" })).toBeVisible();
  return page;
}

/** The given channels' names in the order the sidebar lists them. */
async function order(page: Page, names: string[]): Promise<string[]> {
  const all = await channels(page).locator(".channel__row .channel__name").allTextContents();
  return all.filter((name) => names.includes(name));
}

/** Presses on `from`, moves past the 5px threshold and over `to` (its upper or lower half), and runs `during` before letting go. */
async function drag(page: Page, from: Locator, to: Locator, edge: "before" | "after", during?: () => Promise<void>) {
  const a = (await from.boundingBox())!;
  const b = (await to.boundingBox())!;
  await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
  await page.mouse.down();
  await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2 + 8, { steps: 4 });
  await page.mouse.move(b.x + b.width / 2, edge === "after" ? b.y + b.height * 0.8 : b.y + b.height * 0.2, { steps: 10 });
  if (during) await during();
  await page.mouse.up();
}

async function openChannelMenu(page: Page, name: string, item: string) {
  await channel(page, name).click({ button: "right" });
  await page.getByRole("menuitem", { name: item, exact: true }).click();
}

/** Opens one of the panels in a channel's "More channel actions" menu. */
async function channelAction(page: Page, item: "Threads" | "Pinned messages" | "Server log") {
  await page.getByRole("button", { name: /^More channel actions/ }).click();
  await page.getByRole("menu", { name: "Channel actions" }).getByRole("menuitem", { name: new RegExp(`^${item}`) }).click();
}

test("categories: create with an icon, add channels, move in and out, and fold (remembered after a reload)", async ({ browser }) => {
  test.setTimeout(150_000);
  const anaPage = await admin(browser);
  const benPage = await online(browser, ben);

  // A category from the Create channel dialog: Category type, a name and an icon.
  await channels(anaPage).getByRole("button", { name: "Create text channel" }).click();
  await anaPage.getByRole("dialog", { name: "Create channel" }).getByRole("radio", { name: /^Category/ }).check({ force: true });
  const create = anaPage.getByRole("dialog", { name: "Create category" });
  await create.getByLabel("Category name").fill("Raids");
  const icons = create.getByRole("radiogroup", { name: "Icon" });
  await expect(icons.getByRole("radio", { name: "Folder" })).toBeChecked();
  await icons.getByRole("radio", { name: "Trophy" }).check({ force: true });
  await expect(icons.getByRole("radio", { name: "Trophy" })).toBeChecked();
  await expect(create.getByLabel("Topic", { exact: true })).toHaveCount(0);
  await shot(anaPage, "90-voice-create-category");
  await create.getByRole("button", { name: "Create", exact: true }).click();
  await expect(create).toHaveCount(0);
  await expect(categoryToggle(anaPage, "Raids")).toHaveAttribute("aria-expanded", "true");
  await expect(categoryToggle(anaPage, "Raids").locator(".icon").first()).toHaveText("emoji_events");
  await expect(categoryBlock(anaPage, "Raids")).toContainText("No channels yet. Use + to add one.");
  // Ben, who can't manage channels, doesn't see a heading over nothing.
  await expect(benPage.getByRole("region", { name: SERVER })).toBeVisible();
  await expect(categoryToggle(benPage, "Raids")).toHaveCount(0);

  // The category's + makes a channel inside it, and Ben sees both appear.
  await channels(anaPage).getByRole("button", { name: "Create channel in Raids" }).click();
  const inside = anaPage.getByRole("dialog", { name: "Create channel" });
  await expect(inside.getByRole("combobox", { name: "Category" })).toHaveValue(/.+/);
  await expect(inside.getByRole("combobox", { name: "Category" }).locator("option:checked")).toHaveText("Raids");
  await inside.getByLabel("Channel name").fill("raid-chat");
  await inside.getByRole("button", { name: "Create", exact: true }).click();
  await expect(inside).toHaveCount(0);
  for (const page of [anaPage, benPage]) {
    await expect(categoryBlock(page, "Raids").getByRole("button", { name: /^raid-chat/ })).toBeVisible();
  }
  // Ben has no + on it, and right-clicking its heading offers nothing.
  await expect(channels(benPage).getByRole("button", { name: "Create channel in Raids" })).toHaveCount(0);
  await expect(channels(benPage).getByRole("button", { name: /^Create/ })).toHaveCount(0);
  await categoryToggle(benPage, "Raids").click({ button: "right" });
  await expect(benPage.getByRole("menuitem", { name: "Edit category" })).toHaveCount(0);
  await expect(benPage.getByRole("menuitem", { name: "Delete category" })).toHaveCount(0);
  await benPage.keyboard.press("Escape");
  await shot(benPage, "91-voice-category-member");

  // The Category select moves a channel in, and out again.
  await channels(anaPage).getByRole("button", { name: "Create text channel" }).click();
  const loose = anaPage.getByRole("dialog", { name: "Create channel" });
  await expect(loose.getByRole("radio", { name: /^Text/ })).toBeChecked();
  await expect(loose.getByRole("combobox", { name: "Category" })).toHaveValue("");
  await loose.getByLabel("Channel name").fill("strats");
  await loose.getByRole("button", { name: "Create", exact: true }).click();
  await expect(channel(anaPage, "strats")).toBeVisible();
  await expect(categoryBlock(anaPage, "Raids").getByRole("button", { name: /^strats/ })).toHaveCount(0);
  await openChannelMenu(anaPage, "strats", "Edit channel");
  let edit = anaPage.getByRole("dialog", { name: "Edit text channel" });
  await edit.getByRole("combobox", { name: "Category" }).selectOption({ label: "Raids" });
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(edit).toHaveCount(0);
  for (const page of [anaPage, benPage]) await expect(categoryBlock(page, "Raids").getByRole("button", { name: /^strats/ })).toBeVisible();
  await openChannelMenu(anaPage, "strats", "Edit channel");
  edit = anaPage.getByRole("dialog", { name: "Edit text channel" });
  await expect(edit.getByRole("combobox", { name: "Category" }).locator("option:checked")).toHaveText("Raids");
  await edit.getByRole("combobox", { name: "Category" }).selectOption({ label: "No category" });
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(edit).toHaveCount(0);
  for (const page of [anaPage, benPage]) {
    await expect(channel(page, "strats")).toBeVisible();
    await expect(categoryBlock(page, "Raids").getByRole("button", { name: /^strats/ })).toHaveCount(0);
  }

  // Folding hides its channels, and stays folded after a reload.
  await categoryToggle(anaPage, "Raids").click();
  await expect(categoryToggle(anaPage, "Raids")).toHaveAttribute("aria-expanded", "false");
  await expect(channel(anaPage, "raid-chat")).toHaveCount(0);
  await shot(anaPage, "92-voice-category-folded");
  await anaPage.reload();
  await anaPage.getByRole("button", { name: "Voice", exact: true }).click();
  await anaPage.getByRole("region", { name: SERVER }).getByRole("button", { name: "Connect", exact: true }).click();
  // A saved server's Connect dialog connects straight away.
  await expect(channels(anaPage)).toBeVisible({ timeout: 20_000 });
  await expect(categoryToggle(anaPage, "Raids")).toHaveAttribute("aria-expanded", "false");
  await expect(channel(anaPage, "raid-chat")).toHaveCount(0);
  await categoryToggle(anaPage, "Raids").click();
  await expect(categoryToggle(anaPage, "Raids")).toHaveAttribute("aria-expanded", "true");
  await expect(channel(anaPage, "raid-chat")).toBeVisible();
  // Folding is Ana's alone.
  await expect(categoryToggle(benPage, "Raids")).toHaveAttribute("aria-expanded", "true");

});

test("categories: Edit category renames it and changes its icon, for everyone", async ({ browser }) => {
  test.setTimeout(90_000);
  const id = await makeCategory("Scrims", "emoji_events");
  await makeChannel("scrim-chat", "text", { categoryId: id });
  const anaPage = await admin(browser);
  const benPage = await online(browser, ben);
  await expect(categoryBlock(benPage, "Scrims").getByRole("button", { name: /^scrim-chat/ })).toBeVisible();

  await categoryToggle(anaPage, "Scrims").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Edit category" }).click();
  const editCategory = anaPage.getByRole("dialog", { name: "Edit category" });
  await expect(editCategory.getByLabel("Category name")).toHaveValue("Scrims");
  await expect(editCategory.getByRole("radio", { name: "Trophy" })).toBeChecked();
  await editCategory.getByLabel("Category name").fill("Scrim nights");
  await editCategory.getByRole("radio", { name: "Games" }).check({ force: true });
  await editCategory.getByRole("button", { name: "Save" }).click();
  await expect(editCategory).toHaveCount(0);
  for (const page of [anaPage, benPage]) {
    await expect(categoryToggle(page, "Scrim nights")).toBeVisible();
    await expect(categoryToggle(page, "Scrim nights").locator(".icon").first()).toHaveText("sports_esports");
    await expect(categoryToggle(page, "Scrims")).toHaveCount(0);
    await expect(categoryBlock(page, "Scrim nights").getByRole("button", { name: /^scrim-chat/ })).toBeVisible();
  }
});

test("categories: Delete category, confirmed, leaves its channels uncategorised", async ({ browser }) => {
  test.setTimeout(90_000);
  const id = await makeCategory("Archive");
  await makeChannel("old-news", "text", { categoryId: id });
  const anaPage = await admin(browser);
  const benPage = await online(browser, ben);
  await expect(categoryBlock(benPage, "Archive").getByRole("button", { name: /^old-news/ })).toBeVisible();

  await categoryToggle(anaPage, "Archive").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Delete category" }).click();
  const confirm = anaPage.getByRole("dialog", { name: "Delete category" });
  await expect(confirm).toContainText("Delete Archive? Its channels stay and move out of the category.");
  await confirm.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(confirm).toHaveCount(0);
  // Deleting doesn't fail with a toast.
  await expect(toasts(anaPage, "Delete failed")).toHaveCount(0);
  for (const page of [anaPage, benPage]) {
    await expect(categoryToggle(page, "Archive")).toHaveCount(0);
    await expect(channel(page, "old-news")).toBeVisible();
    await expect(channels(page).locator(".vcategory").getByRole("button", { name: /^old-news/ })).toHaveCount(0);
  }
});

test("reordering: Alt+Arrow and dragging move a channel within its group, for managers only", async ({ browser }) => {
  test.setTimeout(150_000);
  await makeChannel("order-a", "text");
  await makeChannel("order-b", "text");
  await makeChannel("order-c", "text");
  await makeChannel("order-v", "voice");
  const zone = await makeCategory("Drag zone");
  await makeChannel("zoned", "text", { categoryId: zone });
  await makeChannel("other-z", "text", { categoryId: zone });
  const anaPage = await admin(browser);
  const benPage = await online(browser, ben);
  const pair = ["order-a", "order-b"];
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-a", "order-b"]);

  // Alt+ArrowDown on the focused row moves it down; the row keeps focus, and Alt+ArrowUp moves it back.
  const rowA = channel(anaPage, "order-a");
  await expect(rowA).toHaveAttribute("aria-keyshortcuts", "Alt+ArrowUp Alt+ArrowDown");
  await rowA.focus();
  await anaPage.keyboard.press("Alt+ArrowDown");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-b", "order-a"]);
  await expect(channel(anaPage, "order-a")).toBeFocused();
  await anaPage.keyboard.press("Alt+ArrowUp");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-a", "order-b"]);

  // Dragging order-a below order-b shows where it lands, and puts it there for everyone.
  await drag(anaPage, channel(anaPage, "order-a"), channel(anaPage, "order-b"), "after", async () => {
    await expect(block(anaPage, "order-a")).toHaveClass(/is-dragged/);
    await expect(block(anaPage, "order-b")).toHaveClass(/is-after/);
    await shot(anaPage, "93-voice-channel-drag");
  });
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-b", "order-a"]);
  // The release doesn't open the dragged channel.
  await expect(channel(anaPage, "order-a")).not.toHaveAttribute("aria-current", "true");
  await drag(anaPage, channel(anaPage, "order-a"), channel(anaPage, "order-b"), "before");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-a", "order-b"]);

  // Across kinds or categories there is nowhere to land, and nothing moves.
  const everything = ["order-a", "order-b", "order-c", "order-v", "zoned", "other-z"];
  const before = await order(anaPage, everything);
  await drag(anaPage, channel(anaPage, "order-a"), channel(anaPage, "order-v"), "after", async () => {
    await expect(block(anaPage, "order-a")).toHaveClass(/is-dragged/);
    await expect(block(anaPage, "order-v")).not.toHaveClass(/is-(before|after)/);
  });
  await drag(anaPage, channel(anaPage, "order-a"), channel(anaPage, "zoned"), "before", async () => {
    await expect(block(anaPage, "order-a")).toHaveClass(/is-dragged/);
    await expect(block(anaPage, "zoned")).not.toHaveClass(/is-(before|after)/);
  });
  await expect(channels(anaPage).locator(".is-dragged")).toHaveCount(0);
  // A move that does land afterwards proves the two above changed nothing.
  await channel(anaPage, "order-a").focus();
  await anaPage.keyboard.press("Alt+ArrowDown");
  const expected = before.filter((name) => name !== "order-a");
  expected.splice(expected.indexOf("order-b") + 1, 0, "order-a");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, everything)).toEqual(expected);
  await anaPage.keyboard.press("Alt+ArrowUp");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, everything)).toEqual(before);

  // Upward drags: the line is the target's 2px ::after, drawn over the rows.
  const group = ["order-a", "order-b", "order-c"];
  const line = (page: Page, name: string) => block(page, name).evaluate((element) => {
    const style = getComputedStyle(element, "::after");
    return { height: style.height, position: style.position, content: style.content };
  });
  await drag(anaPage, channel(anaPage, "order-c"), channel(anaPage, "order-a"), "before", async () => {
    await expect(block(anaPage, "order-c")).toHaveClass(/is-dragged/);
    await expect(block(anaPage, "order-a")).toHaveClass(/is-before/);
    expect(await line(anaPage, "order-a")).toMatchObject({ height: "2px", position: "absolute", content: '""' });
    await shot(anaPage, "polish-drag-line-up");
  });
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, group)).toEqual(["order-c", "order-a", "order-b"]);
  // Down to last place, then to first through the "Text channels" heading.
  await drag(anaPage, channel(anaPage, "order-c"), channel(anaPage, "order-b"), "after", async () => {
    await expect(block(anaPage, "order-b")).toHaveClass(/is-after/);
    expect(await line(anaPage, "order-b")).toMatchObject({ height: "2px" });
  });
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, group)).toEqual(["order-a", "order-b", "order-c"]);
  const heading = channels(anaPage).getByText("Text channels", { exact: true });
  await drag(anaPage, channel(anaPage, "order-c"), heading, "after", async () => {
    await expect(block(anaPage, "order-c")).toHaveClass(/is-dragged/);
    // The line goes above the first text channel, whichever other tests left there.
    await expect(channels(anaPage).locator(".is-before, .is-after")).toHaveCount(1);
    await expect(channels(anaPage).locator(".channel.is-before").first()).toHaveClass(/is-before/);
    await expect(channels(anaPage).locator(".channel.is-before").first()).not.toHaveClass(/is-dragged/);
  });
  for (const page of [anaPage, benPage]) {
    await expect.poll(() => order(page, group)).toEqual(["order-c", "order-a", "order-b"]);
    // First place in the whole text group.
    await expect(channels(page).locator(".channel__row .channel__name").first()).toHaveText("order-c");
  }
  await drag(anaPage, channel(anaPage, "order-c"), channel(anaPage, "order-b"), "after");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, group)).toEqual(["order-a", "order-b", "order-c"]);
  // Upward inside a category, to its first place through the category's header.
  const inZone = ["zoned", "other-z"];
  await expect.poll(() => order(anaPage, inZone)).toEqual(["zoned", "other-z"]);
  // Earlier tests left more rows than the sidebar shows: bring the category and its channels into view first.
  await categoryToggle(anaPage, "Drag zone").scrollIntoViewIfNeeded();
  await channel(anaPage, "other-z").scrollIntoViewIfNeeded();
  await drag(anaPage, channel(anaPage, "other-z"), categoryToggle(anaPage, "Drag zone"), "after", async () => {
    await expect(block(anaPage, "other-z")).toHaveClass(/is-dragged/);
    await expect(block(anaPage, "zoned")).toHaveClass(/is-before/);
  });
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, inZone)).toEqual(["other-z", "zoned"]);
  await channel(anaPage, "other-z").focus();
  await anaPage.keyboard.press("Alt+ArrowDown");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, inZone)).toEqual(["zoned", "other-z"]);
  await expect(channels(anaPage).locator(".is-dragged")).toHaveCount(0);

  // Ben can't drag or nudge channels.
  await expect(channel(benPage, "order-a")).not.toHaveAttribute("aria-keyshortcuts", /.+/);
  await drag(benPage, channel(benPage, "order-a"), channel(benPage, "order-b"), "after", async () => {
    await expect(channels(benPage).locator(".is-dragged")).toHaveCount(0);
    await expect(block(benPage, "order-b")).not.toHaveClass(/is-after/);
  });
  await channel(benPage, "order-a").focus();
  await benPage.keyboard.press("Alt+ArrowDown");
  // Ana's own nudge after Ben's tries shows the order was untouched.
  await channel(anaPage, "order-b").focus();
  await anaPage.keyboard.press("Alt+ArrowUp");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-b", "order-a"]);
  await anaPage.keyboard.press("Alt+ArrowDown");
  for (const page of [anaPage, benPage]) await expect.poll(() => order(page, pair)).toEqual(["order-a", "order-b"]);

  // Holding a person and dropping them on a voice channel still moves them, and starts no channel drag.
  await expect(block(anaPage, "Lobby")).toContainText("ben");
  const voiceOrder = await order(anaPage, ["Lobby", "order-v"]);
  await drag(anaPage, person(anaPage, "ben"), channel(anaPage, "order-v"), "after", async () => {
    await expect(anaPage.locator(".vheld")).toContainText("ben");
    await expect(channels(anaPage).locator(".is-dragged")).toHaveCount(0);
    await expect(block(anaPage, "order-v")).toHaveClass(/is-drop/);
  });
  for (const page of [anaPage, benPage]) await expect(block(page, "order-v")).toContainText("ben", { timeout: 20_000 });
  expect(await order(anaPage, ["Lobby", "order-v"])).toEqual(voiceOrder);
});

test("channel info: toggles beside the chat, swaps with the other panels, and shows the description safely", async ({ browser }) => {
  test.setTimeout(120_000);
  await makeChannel("lore", "text");
  const anaPage = await admin(browser);
  const benPage = await online(browser, ben);

  // A voice channel: codec, who's in it, and its details.
  await channel(anaPage, "Lobby").click();
  const info = anaPage.getByRole("complementary", { name: "Channel info" });
  const toggle = anaPage.getByRole("button", { name: "Channel info", exact: true });
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(info).toBeVisible();
  await expect(info.getByRole("heading", { name: "Lobby" })).toBeVisible();
  await expect(info).toContainText(`Voice channel · ${SERVER}`);
  await expect(info).toContainText("64 kbps Opus");
  await expect(info.getByRole("img", { name: "2 people in this channel" })).toBeVisible();
  for (const [name, value] of [["Screen sharing", "On"], ["Access", "Open"], ["Encryption", "End-to-end"], ["Default channel", "Yes"]]) {
    await expect(info.locator(".vinfo__row").filter({ hasText: name })).toContainText(value);
  }
  await shot(anaPage, "94-voice-channel-info");

  // One side panel at a time: the server log, pins and search each take its place.
  await channelAction(anaPage, "Server log");
  await expect(anaPage.getByRole("complementary", { name: "Server log" })).toBeVisible();
  await expect(info).toHaveCount(0);
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.click();
  await expect(info).toBeVisible();
  await expect(anaPage.getByRole("complementary", { name: "Server log" })).toHaveCount(0);
  await channelAction(anaPage, "Pinned messages");
  await expect(anaPage.getByRole("complementary", { name: "Pinned messages" })).toBeVisible();
  await expect(info).toHaveCount(0);
  await toggle.click();
  await expect(anaPage.getByRole("complementary", { name: "Pinned messages" })).toHaveCount(0);
  await anaPage.getByRole("searchbox", { name: "Search messages" }).fill("anything");
  await anaPage.getByRole("searchbox", { name: "Search messages" }).press("Enter");
  await expect(anaPage.getByRole("complementary", { name: "Search results" })).toBeVisible();
  await expect(info).toHaveCount(0);
  await toggle.click();
  await expect(anaPage.getByRole("complementary", { name: "Search results" })).toHaveCount(0);
  await expect(info).toBeVisible();
  // The button closes it again, as does its own close button.
  await toggle.click();
  await expect(info).toHaveCount(0);
  await toggle.click();
  await info.getByRole("button", { name: "Close channel info" }).click();
  await expect(info).toHaveCount(0);

  // Ben has #lore's info open when Ana writes its description.
  await benPage.route("https://pictures.example.com/**", (route) => route.fulfill({ contentType: "image/png", body: PNG }));
  await benPage.evaluate(() => {
    const opened: string[] = [];
    (window as unknown as { __opened: string[] }).__opened = opened;
    window.open = ((url?: string | URL) => {
      opened.push(String(url));
      return null;
    }) as typeof window.open;
  });
  await channel(benPage, "lore").click();
  await benPage.getByRole("button", { name: "Channel info", exact: true }).click();
  const benInfo = benPage.getByRole("complementary", { name: "Channel info" });
  const description = benInfo.getByRole("region", { name: "Description" });
  await expect(description).toHaveText("No description set.");
  await expect(benInfo.getByRole("heading", { name: "#lore" })).toBeVisible();
  await expect(benInfo).toContainText(`Text channel · ${SERVER}`);

  await openChannelMenu(anaPage, "lore", "Edit channel");
  const edit = anaPage.getByRole("dialog", { name: "Edit text channel" });
  await expect(edit.getByLabel("User limit")).toHaveCount(0);
  await edit.getByLabel("Description").fill("House rules: be kind.\nWiki: https://wiki.example.com/raids (read it).\nMap https://pictures.example.com/map.png\njavascript:alert(1)");
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(edit).toHaveCount(0);

  await expect(description).toContainText("House rules: be kind.");
  await expect(description).toContainText("javascript:alert(1)");
  const wiki = description.getByRole("link", { name: "https://wiki.example.com/raids", exact: true });
  await expect(wiki).toHaveAttribute("href", "https://wiki.example.com/raids");
  await expect(description.getByRole("link")).toHaveCount(2);
  await expect(description.locator('a[href^="javascript"]')).toHaveCount(0);
  const appUrl = benPage.url();
  await wiki.click();
  await expect.poll(() => benPage.evaluate(() => (window as unknown as { __opened: string[] }).__opened)).toEqual(["https://wiki.example.com/raids"]);
  expect(benPage.url()).toBe(appUrl);
  // The picture loads only when asked for.
  const reveal = description.getByRole("button", { name: /^Show image/ });
  await expect(reveal).toContainText("pictures.example.com will see that you viewed it.");
  await expect(description.getByRole("img")).toHaveCount(0);
  await reveal.click();
  await expect(description.getByRole("img", { name: "Image from pictures.example.com" })).toBeVisible();
  await shot(benPage, "95-voice-channel-description");
});

test("user limit: a full channel turns newcomers away, shows 1/1, and admins still join or move people in", async ({ browser }) => {
  test.setTimeout(150_000);
  await makeChannel("Duo", "voice");
  const anaPage = await admin(browser);
  const benPage = await online(browser, ben);
  const caraPage = await online(browser, cara);

  await openChannelMenu(anaPage, "Duo", "Edit channel");
  const edit = anaPage.getByRole("dialog", { name: "Edit voice channel" });
  await expect(edit.getByLabel("User limit")).toHaveAttribute("placeholder", "No limit");
  await edit.getByLabel("User limit").fill("1");
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(edit).toHaveCount(0);
  for (const page of [anaPage, benPage, caraPage]) await expect(channel(page, "Duo").locator(".channel__limit")).toHaveText("0/1");

  // Ben takes the one place.
  await channel(benPage, "Duo").dblclick();
  for (const page of [anaPage, benPage, caraPage]) {
    await expect(block(page, "Duo")).toContainText("ben", { timeout: 20_000 });
    await expect(channel(page, "Duo").locator(".channel__limit")).toHaveText("1/1");
  }
  await expect(channel(caraPage, "Duo")).toHaveAccessibleName(/1 of 1 places taken/);

  // Cara is refused, with the reason in a toast, and stays in the Lobby.
  await channel(caraPage, "Duo").dblclick();
  await expect(toasts(caraPage, "This channel is full.")).toBeVisible({ timeout: 20_000 });
  await shot(caraPage, "96-voice-channel-full");
  await expect(block(caraPage, "Lobby")).toContainText("cara");
  await expect(block(caraPage, "Duo")).not.toContainText("cara");

  // Channel info counts the places.
  await channel(anaPage, "Duo").click();
  await anaPage.getByRole("button", { name: "Channel info", exact: true }).click();
  await expect(anaPage.getByRole("complementary", { name: "Channel info" }).getByRole("img", { name: "1 of 1 people in this channel" })).toBeVisible();

  // Ana manages channels, so she joins all the same.
  await channel(anaPage, "Duo").dblclick();
  for (const page of [anaPage, benPage]) {
    await expect(block(page, "Duo")).toContainText("ana", { timeout: 20_000 });
    await expect(channel(page, "Duo").locator(".channel__limit")).toHaveText("2/1");
  }
  // And she can move Cara in by dragging her there.
  await person(anaPage, "cara").dragTo(channel(anaPage, "Duo"));
  for (const page of [anaPage, caraPage]) await expect(block(page, "Duo")).toContainText("cara", { timeout: 20_000 });
  await expect(channel(caraPage, "Duo").locator(".channel__limit")).toHaveText("3/1");
});

test("server log: filters in its options menu, mute, and one-line entries with the time first", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await online(browser, ana);
  const benPage = await online(browser, ben);
  await expect(person(anaPage, "ben")).toBeVisible();
  // Something to log under Moves as well as People.
  await benPage.getByRole("button", { name: "Leave voice" }).click();
  await expect(block(anaPage, "Lobby")).not.toContainText("ben");

  await channel(anaPage, "Lobby").click();
  await channelAction(anaPage, "Server log");
  const log = anaPage.getByRole("complementary", { name: "Server log" });
  const events = log.getByRole("log", { name: "Server events" });
  await expect(events.locator(".vlogline--people").filter({ hasText: "ben" }).first()).toBeVisible();
  await expect(events.locator(".vlogline--moves").first()).toBeVisible();

  // Filters are checkboxes in the options menu, which stays open as they change.
  await log.getByRole("button", { name: "Server log options" }).click();
  const menu = log.getByRole("menu", { name: "Server log options" });
  for (const name of ["People", "Moves", "Status", "Files"]) {
    await expect(menu.getByRole("menuitemcheckbox", { name })).toHaveAttribute("aria-checked", "true");
  }
  await menu.getByRole("menuitemcheckbox", { name: "People" }).click();
  await expect(menu).toBeVisible();
  await expect(menu.getByRole("menuitemcheckbox", { name: "People" })).toHaveAttribute("aria-checked", "false");
  await menu.getByRole("menuitemcheckbox", { name: "Status" }).click();
  await expect(menu).toBeVisible();
  await expect(menu.getByRole("menuitemcheckbox", { name: "Status" })).toHaveAttribute("aria-checked", "false");
  await expect(log).toContainText("Showing Moves, Files");
  await expect(events.locator(".vlogline--people")).toHaveCount(0);
  await expect(events.locator(".vlogline--moves").first()).toBeVisible();
  await shot(anaPage, "97-voice-log-filters");
  await log.getByRole("button", { name: "Server log options" }).click();
  await expect(menu).toHaveCount(0);
  await log.getByRole("button", { name: "Show all" }).click();
  await expect(log.getByRole("button", { name: "Show all" })).toHaveCount(0);
  await expect(log).not.toContainText("Showing");
  await expect(events.locator(".vlogline--people").first()).toBeVisible();

  // Each entry is one line: the time, then what happened, side by side.
  const entry = events.locator(".vlogline").first();
  await expect(entry.locator(":scope > *").first()).toHaveClass(/vlogline__time/);
  await expect(entry.locator(".vlogline__time")).toHaveText(/\d/);
  const time = (await entry.locator(".vlogline__time").boundingBox())!;
  const text = (await entry.locator(".vlogline__text").boundingBox())!;
  expect(time.x).toBeLessThan(text.x);
  expect(Math.abs(time.y + time.height / 2 - (text.y + text.height / 2))).toBeLessThan(8);
  const lineHeight = await entry.evaluate((element) => parseFloat(getComputedStyle(element).lineHeight) || 20);
  expect((await entry.boundingBox())!.height).toBeLessThan(lineHeight * 1.8);

  // Muting the feed is a menu item; the menu closes and the header shows it's muted.
  await log.getByRole("button", { name: "Server log options" }).click();
  await menu.getByRole("menuitem", { name: "Mute the feed" }).click();
  await expect(menu).toHaveCount(0);
  await expect(log.getByRole("img", { name: "Muted" })).toBeVisible();
  // While muted, Ben coming back adds nothing.
  const count = await events.locator(".vlogline").count();
  await channel(benPage, "Lobby").dblclick();
  await expect(block(anaPage, "Lobby")).toContainText("ben", { timeout: 20_000 });
  await expect(events.locator(".vlogline")).toHaveCount(count);
  await log.getByRole("button", { name: "Server log options" }).click();
  await menu.getByRole("menuitem", { name: "Unmute the feed" }).click();
  await expect(log.getByRole("img", { name: "Muted" })).toHaveCount(0);
});

test("files: an upload shows a row then joins the list; too large and empty files stay as failed rows", async ({ browser }) => {
  test.setTimeout(120_000);
  await makeChannel("files-room", "text");
  // A small limit, read live by the server and sent with the file list.
  server.cli("set", "maxFileMb", "1");
  try {
    const page = await online(browser, ben);
    // The upload is held at the network until the row has been seen.
    let release!: () => void;
    const held = new Promise<void>((done) => { release = done; });
    await page.route(/\/api\/files\?channel=/, async (route) => {
      if (route.request().method() !== "POST") return route.fallback();
      await held;
      await route.continue();
    });

    await openChannelMenu(page, "files-room", "Files");
    const dialog = page.getByRole("dialog", { name: "Files in files-room" });
    await expect(dialog).toContainText("Upload a file or drop it here to share it with the server.");
    const picker = dialog.getByLabel("Choose files to upload");
    await picker.setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("bring snacks\n".repeat(100)) });
    const uploads = dialog.getByRole("list", { name: "Uploads" });
    await expect(uploads.getByRole("listitem").filter({ hasText: "notes.txt" })).toBeVisible();
    await expect(uploads.getByRole("progressbar", { name: "Uploading notes.txt" })).toBeVisible();
    await expect(uploads.getByRole("button", { name: "Cancel uploading notes.txt" })).toBeVisible();
    await shot(page, "98-voice-files-uploading");
    release();
    await expect(dialog.getByRole("list", { name: "Files" }).getByRole("listitem").filter({ hasText: "notes.txt" })).toBeVisible({ timeout: 20_000 });
    await expect(uploads).toHaveCount(0);

    // Too large: refused before sending, kept as a row with the limit, until dismissed.
    await picker.setInputFiles({ name: "replay.bin", mimeType: "application/octet-stream", buffer: Buffer.alloc(2 * 1024 * 1024, 7) });
    const big = uploads.getByRole("listitem").filter({ hasText: "replay.bin" });
    await expect(big).toContainText("Too large · the limit is 1 MB");
    await expect(big.getByRole("button", { name: "Retry replay.bin" })).toHaveCount(0);
    // Empty: nothing to send.
    await picker.setInputFiles({ name: "blank.txt", mimeType: "text/plain", buffer: Buffer.alloc(0) });
    const empty = uploads.getByRole("listitem").filter({ hasText: "blank.txt" });
    await expect(empty).toContainText("Empty file · nothing to upload");
    // No toast for either: the rows say it.
    await expect(toasts(page, "Couldn't upload")).toHaveCount(0);
    await shot(page, "99-voice-files-failed");
    await big.getByRole("button", { name: "Dismiss replay.bin" }).click();
    await expect(big).toHaveCount(0);
    await empty.getByRole("button", { name: "Dismiss blank.txt" }).click();
    await expect(uploads).toHaveCount(0);
    await expect(dialog.getByRole("list", { name: "Files" })).not.toContainText("replay.bin");
  } finally {
    server.cli("set", "maxFileMb", "100");
  }
});

test("saved servers: removal from the switcher, confirmed, and removing the connected one disconnects", async ({ browser }) => {
  test.setTimeout(90_000);
  // A second saved server, from an earlier session.
  const page = await server.openApp(browser, cara, {
    init: () => {
      const key = "invid.voice.servers";
      const saved = JSON.parse(localStorage.getItem(key) || "[]") as { host: string; port: number }[];
      if (!saved.some((item) => item.port === 9)) localStorage.setItem(key, JSON.stringify([...saved, { host: "127.0.0.1", port: 9, name: "Old Haunt" }]));
    },
  });
  await connectTo(page);
  await voiceUp(page);
  await expect(page.getByTitle("Switch server")).toContainText("online");

  const switcher = page.getByRole("menu", { name: "Voice servers" });
  await page.getByTitle("Switch server").click();
  await expect(switcher).toContainText("Old Haunt");
  await expect(switcher).toContainText("127.0.0.1:9");
  await expect(switcher.getByRole("menuitem", { name: `Remove ${SERVER} from saved servers` })).toBeVisible();
  await shot(page, "100-voice-saved-servers");
  // Cancel keeps it.
  await switcher.getByRole("menuitem", { name: "Remove Old Haunt from saved servers" }).click();
  let confirm = page.getByRole("dialog", { name: "Remove saved server" });
  await expect(confirm).toContainText("Remove Old Haunt (127.0.0.1:9) from your saved servers?");
  await expect(confirm).not.toContainText("disconnected");
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(confirm).toHaveCount(0);
  await page.getByTitle("Switch server").click();
  await expect(switcher).toContainText("Old Haunt");

  // Removing the server she's connected to says so, and disconnects first.
  await switcher.getByRole("menuitem", { name: `Remove ${SERVER} from saved servers` }).click();
  confirm = page.getByRole("dialog", { name: "Remove saved server" });
  await expect(confirm).toContainText(`Remove ${SERVER} (${server.address}) from your saved servers?`);
  await expect(confirm).toContainText("You're connected to it now, so you'll be disconnected first.");
  await confirm.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(confirm).toHaveCount(0);
  await expect(voiceBar(page)).toHaveCount(0);
  await expect(channels(page)).toHaveCount(0);

  // One left: listed, without a remove button.
  await page.getByTitle("Switch server").click();
  await expect(switcher).toContainText("Old Haunt");
  await expect(switcher).not.toContainText(SERVER);
  await expect(switcher.getByRole("menuitem", { name: /^Remove / })).toHaveCount(0);
});

test("voice bar: the options menu, sharing through the system picker, and Disconnect", async ({ browser }) => {
  test.setTimeout(120_000);
  const benPage = await online(browser, ben);
  const caraPage = await online(browser, cara);
  await expect(block(benPage, "Lobby")).toContainText("cara");

  // The menu: Share your screen and Disconnect.
  const bar = voiceBar(benPage);
  await expect(bar.getByTitle(`Open ${SERVER}`)).toBeVisible();
  await bar.getByRole("button", { name: "More voice options" }).click();
  const menu = benPage.getByRole("menu", { name: "Voice options" });
  await expect(menu.getByRole("menuitem")).toHaveText([/Share your screen$/, /Disconnect$/]);
  await shot(benPage, "101-voice-bar-menu");
  await menu.getByRole("menuitem", { name: "Share your screen" }).click();
  await expect(menu).toHaveCount(0);

  // Without the in-app picker, the system asks what to share; quality and sound are chosen here.
  const popover = benPage.getByRole("dialog", { name: "Share your screen" });
  await expect(popover).toContainText("Your system will ask what to share.");
  await expect(popover.getByRole("radiogroup")).toHaveCount(0);
  const resolution = popover.getByRole("group", { name: "Resolution" });
  await expect(resolution.getByRole("button")).toHaveText(["720p", "1080p"]);
  await expect(resolution.getByRole("button", { name: "1080p" })).toHaveAttribute("aria-pressed", "true");
  await resolution.getByRole("button", { name: "720p" }).click();
  await expect(resolution.getByRole("button", { name: "720p" })).toHaveAttribute("aria-pressed", "true");
  await expect(resolution.getByRole("button", { name: "1080p" })).toHaveAttribute("aria-pressed", "false");
  const rate = popover.getByRole("group", { name: "Frame rate" });
  for (const fps of [15, 30, 60]) await expect(rate.getByRole("button", { name: `${fps} frames per second` })).toBeVisible();
  await rate.getByRole("button", { name: "15 frames per second" }).click();
  await expect(rate.getByRole("button", { name: "15 frames per second" })).toHaveAttribute("aria-pressed", "true");
  const audio = popover.getByRole("switch", { name: "Share audio" });
  await expect(audio).toBeChecked();
  await audio.uncheck({ force: true });
  await expect(audio).not.toBeChecked();
  await shot(benPage, "102-voice-share-popover");
  await popover.getByRole("button", { name: "Go live" }).click();
  await expect(popover).toHaveCount(0, { timeout: 20_000 });

  // Live: the tag in the bar, Cara watches, and the popover shows what is sent.
  await expect(bar.getByTitle("You're sharing your screen")).toHaveText("Live");
  await expect(caraPage.getByLabel("Screen shares")).toContainText("ben's screen", { timeout: 20_000 });
  await bar.getByRole("button", { name: "More voice options" }).click();
  await menu.getByRole("menuitem", { name: "Screen share (live)" }).click();
  const live = benPage.getByRole("dialog", { name: "You're sharing" });
  await expect(live).toContainText("Your screen");
  await expect(live).toContainText("720p · 15 fps · no audio");
  await expect(live.getByLabel("Preview of your screen share")).toBeVisible();
  await shot(benPage, "103-voice-sharing");
  await live.getByRole("button", { name: "Stop sharing" }).click();
  await expect(live).toHaveCount(0);
  await expect(bar.getByTitle("You're sharing your screen")).toHaveCount(0);
  await expect(caraPage.getByLabel("Screen shares")).toHaveCount(0, { timeout: 20_000 });

  // Disconnect, from the same menu.
  await bar.getByRole("button", { name: "More voice options" }).click();
  await menu.getByRole("menuitem", { name: "Disconnect" }).click();
  await expect(voiceBar(benPage)).toHaveCount(0);
  await expect(benPage.getByTitle("Switch server")).toContainText(`Saved server · ${server.address}`);
  await expect(person(caraPage, "ben")).toHaveCount(0, { timeout: 20_000 });
});

/**
 * The capture test seam (capture.ts): two screens and two windows with JPEG
 * thumbnails (base64, as the app sends them), and a socket that streams
 * 320×180 I420 frames of one colour at 10 a second. Like the app, every start
 * answers a new socket address, and a switch closes the running capture's
 * socket before it answers. `window.__endCapture(reason)` sends the "ended"
 * message; `window.__hideSource(id, hidden)` takes a source out of the list
 * (a window minimised or closed) or puts it back.
 */
function fakeCapture() {
  const w = window as unknown as Record<string, unknown>;
  const starts: unknown[] = [];
  const stops: string[] = [];
  const hidden = new Set<string>();
  let live: { send(data: ArrayBuffer): void; close(): void } | null = null;
  w.__captureStarts = starts;
  w.__captureStops = () => stops.length;
  w.__hideSource = (id: string, hide: boolean) => (hide ? hidden.add(id) : hidden.delete(id));
  const thumbnail = async (hue: number) => {
    const canvas = new OffscreenCanvas(32, 18);
    const context = canvas.getContext("2d")!;
    context.fillStyle = `hsl(${hue} 70% 50%)`;
    context.fillRect(0, 0, 32, 18);
    const bytes = new Uint8Array(await (await canvas.convertToBlob({ type: "image/jpeg" })).arrayBuffer());
    return btoa(String.fromCharCode(...bytes));
  };
  const frame = () => {
    const width = 320;
    const height = 180;
    const luma = width * height;
    const chroma = (width / 2) * (height / 2);
    const buffer = new ArrayBuffer(9 + luma + 2 * chroma);
    const view = new DataView(buffer);
    view.setUint8(0, 1);
    view.setUint32(1, width, true);
    view.setUint32(5, height, true);
    const body = new Uint8Array(buffer, 9);
    body.fill(81, 0, luma);
    body.fill(90, luma, luma + chroma);
    body.fill(240, luma + chroma);
    return buffer;
  };
  class FakeSocket {
    binaryType = "blob";
    readyState = 0;
    onopen: ((event: unknown) => void) | null = null;
    onmessage: ((event: { data: unknown }) => void) | null = null;
    onclose: ((event: unknown) => void) | null = null;
    private timer = 0;
    constructor(readonly url: string) {
      setTimeout(() => {
        if (this.readyState !== 0) return;
        this.readyState = 1;
        this.onopen?.({});
        this.timer = window.setInterval(() => this.send(frame()), 100);
        live = this;
      }, 0);
    }
    send(data: ArrayBuffer) {
      if (this.readyState === 1) this.onmessage?.({ data });
    }
    close() {
      if (this.readyState > 1) return;
      this.readyState = 3;
      clearInterval(this.timer);
      if (live === this) live = null;
      setTimeout(() => this.onclose?.({}), 0);
    }
  }
  w.__endCapture = (reason: string) => {
    const bytes = new TextEncoder().encode(reason);
    const message = new Uint8Array(bytes.length + 1);
    message[0] = 3;
    message.set(bytes, 1);
    live?.send(message.buffer);
  };
  const all = [
    { id: "screen:1", kind: "screen", name: "Main display", detail: "1920 × 1080 · Main", hue: 200 },
    { id: "screen:2", kind: "screen", name: "Side display", detail: "1280 × 1024", hue: 120 },
    { id: "window:1", kind: "window", name: "Raid planner", detail: "planner.exe", hue: 30 },
    { id: "window:2", kind: "window", name: "Patch notes", detail: "notepad.exe", hue: 300 },
  ];
  w.__invidCapture = {
    sources: async () => ({
      audio: false,
      sources: await Promise.all(all.filter((source) => !hidden.has(source.id)).map(async ({ hue, ...source }) => ({ ...source, thumbnail: await thumbnail(hue) }))),
    }),
    start: async (options: { source: string }) => {
      starts.push(options);
      // The new capture runs before the old one stops, whose socket closes before this answers.
      live?.close();
      await new Promise((resolve) => setTimeout(resolve, 50));
      return { url: `ws://capture.test/${starts.length}/${options.source}`, width: 320, height: 180, audio: false };
    },
    stop: async (url: string) => { stops.push(url); },
    socket: (url: string) => new FakeSocket(url),
  };
}

test("in-app picker: fake screens and windows, a live share the other side sees, switching source, and the capture ending", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await online(browser, ana, fakeCapture);
  const benPage = await online(browser, ben);
  await expect(block(anaPage, "Lobby")).toContainText("ben");
  const native = await anaPage.evaluate(() => typeof (window as unknown as { MediaStreamTrackGenerator?: unknown }).MediaStreamTrackGenerator === "function"
    && typeof VideoFrame === "function" && typeof AudioWorkletNode === "function");

  const bar = voiceBar(anaPage);
  await bar.getByRole("button", { name: "More voice options" }).click();
  await anaPage.getByRole("menu", { name: "Voice options" }).getByRole("menuitem", { name: "Share your screen" }).click();
  const popover = anaPage.getByRole("dialog", { name: "Share your screen" });
  if (!native) {
    // Without MediaStreamTrackGenerator and VideoFrame the seam is not used: the system picker it is.
    console.warn("[voice-modes] MediaStreamTrackGenerator/VideoFrame unavailable: checked the system-picker fallback only.");
    await expect(popover).toContainText("Your system will ask what to share.");
    await expect(popover.getByRole("radiogroup")).toHaveCount(0);
    return;
  }

  // Screens and Windows, each a radio group of tiles with the first chosen.
  await expect(popover).not.toContainText("Your system will ask what to share.");
  const kinds = popover.getByRole("group", { name: "Source type" });
  await expect(kinds.getByRole("button", { name: "Screens" })).toHaveAttribute("aria-pressed", "true");
  const screens = popover.getByRole("radiogroup", { name: "Screens" });
  await expect(screens.getByRole("radio")).toHaveCount(2);
  await expect(screens.getByRole("radio", { name: /^Main display/ })).toHaveAttribute("aria-checked", "true");
  await expect(screens.getByRole("radio", { name: /^Side display/ })).toHaveAttribute("aria-checked", "false");
  await expect(screens.getByRole("radio", { name: /^Main display/ })).toContainText("1920 × 1080 · Main");
  await expect(screens.locator("img").first()).toHaveJSProperty("complete", true);
  expect(await screens.locator("img").first().evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(32);
  // The system's sound isn't offered by this fake.
  await expect(popover.getByRole("switch", { name: "Share audio" })).toBeDisabled();
  await kinds.getByRole("button", { name: "Windows" }).click();
  const windows = popover.getByRole("radiogroup", { name: "Windows" });
  await expect(windows.getByRole("radio")).toHaveCount(2);
  await expect(windows.getByRole("radio", { name: /^Raid planner/ })).toHaveAttribute("aria-checked", "true");
  await windows.getByRole("radio", { name: /^Patch notes/ }).click();
  await expect(windows.getByRole("radio", { name: /^Patch notes/ })).toHaveAttribute("aria-checked", "true");
  await expect(windows.getByRole("radio", { name: /^Raid planner/ })).toHaveAttribute("aria-checked", "false");
  await shot(anaPage, "104-voice-share-picker");

  // The picked window goes away (minimised): nothing takes its place, and Go live waits for a new pick.
  await anaPage.evaluate(() => (window as unknown as { __hideSource: (id: string, hide: boolean) => void }).__hideSource("window:2", true));
  await expect(windows.getByRole("radio")).toHaveCount(1, { timeout: 10_000 });
  await expect(windows.getByRole("radio", { name: /^Raid planner/ })).toHaveAttribute("aria-checked", "false");
  await expect(popover).toContainText("That window is no longer available. Pick another.");
  await expect(popover.getByRole("button", { name: "Go live" })).toBeDisabled();
  // Back again, it is the one chosen.
  await anaPage.evaluate(() => (window as unknown as { __hideSource: (id: string, hide: boolean) => void }).__hideSource("window:2", false));
  await expect(windows.getByRole("radio", { name: /^Patch notes/ })).toHaveAttribute("aria-checked", "true", { timeout: 10_000 });
  await expect(popover.getByRole("button", { name: "Go live" })).toBeEnabled();
  await popover.getByRole("button", { name: "Go live" }).click();
  await expect(popover).toHaveCount(0, { timeout: 20_000 });
  expect(await anaPage.evaluate(() => (window as unknown as { __captureStarts: { source: string }[] }).__captureStarts.map((start) => start.source))).toEqual(["window:2"]);

  // Ben sees it on his stage, with frames coming through.
  await expect(bar.getByTitle("You're sharing your screen")).toHaveText("Live");
  const stage = benPage.getByLabel("Screen shares");
  await expect(stage).toContainText("ana's screen", { timeout: 20_000 });
  await expect.poll(() => stage.locator("video").evaluate((video: HTMLVideoElement) => video.videoWidth), { timeout: 20_000 }).toBeGreaterThan(0);
  await shot(benPage, "105-voice-share-from-picker");

  // Change source: the picker again, then Switch source keeps the share live,
  // though the first capture's socket closes while the switch is answered.
  await bar.getByRole("button", { name: "More voice options" }).click();
  await anaPage.getByRole("menu", { name: "Voice options" }).getByRole("menuitem", { name: "Screen share (live)" }).click();
  const live = anaPage.getByRole("dialog", { name: "You're sharing" });
  await expect(live).toContainText("Patch notes");
  await live.getByRole("button", { name: "Change source" }).click();
  const change = anaPage.getByRole("dialog", { name: "Change source" });
  await change.getByRole("group", { name: "Source type" }).getByRole("button", { name: "Screens" }).click();
  await change.getByRole("radiogroup", { name: "Screens" }).getByRole("radio", { name: /^Side display/ }).click();
  await change.getByRole("button", { name: "Switch source" }).click();
  await expect(change).toHaveCount(0, { timeout: 20_000 });
  expect(await anaPage.evaluate(() => (window as unknown as { __captureStarts: { source: string }[] }).__captureStarts.map((start) => start.source))).toEqual(["window:2", "screen:2"]);
  await expect(bar.getByTitle("You're sharing your screen")).toHaveText("Live");
  await expect(stage).toContainText("ana's screen");
  await anaPage.waitForTimeout(1500);
  await expect(toasts(anaPage, "Screen share ended")).toHaveCount(0);
  await expect(bar.getByTitle("You're sharing your screen")).toHaveText("Live");
  await expect(stage).toContainText("ana's screen");
  expect(await anaPage.evaluate(() => (window as unknown as { __captureStops: () => number }).__captureStops())).toBe(0);
  // Frames from the new capture still reach Ben.
  const frames = await stage.locator("video").evaluate((video: HTMLVideoElement) => video.getVideoPlaybackQuality().totalVideoFrames);
  await expect.poll(() => stage.locator("video").evaluate((video: HTMLVideoElement) => video.getVideoPlaybackQuality().totalVideoFrames), { timeout: 20_000 }).toBeGreaterThan(frames);
  await bar.getByRole("button", { name: "More voice options" }).click();
  await anaPage.getByRole("menu", { name: "Voice options" }).getByRole("menuitem", { name: "Screen share (live)" }).click();
  await expect(live).toContainText("Side display");
  await live.getByRole("button", { name: "Close" }).click();
  await expect(live).toHaveCount(0);

  // The capture ends by itself (the window closed): the share stops and says why.
  await anaPage.evaluate(() => (window as unknown as { __endCapture: (reason: string) => void }).__endCapture("The shared window was closed."));
  await expect(toasts(anaPage, "Screen share ended")).toContainText("The shared window was closed.");
  await expect(bar.getByTitle("You're sharing your screen")).toHaveCount(0);
  await expect(stage).toHaveCount(0, { timeout: 20_000 });
  await expect.poll(() => anaPage.evaluate(() => (window as unknown as { __captureStops: () => number }).__captureStops())).toBeGreaterThan(0);
  await shot(anaPage, "106-voice-share-ended");
});

test("a server without the new features: no Category type, no Description or User limit", async ({ browser }) => {
  test.setTimeout(90_000);
  const page = await server.openApp(browser, ana);
  // An older server: its hello has no features and no categories.
  let rewritten = 0;
  await page.routeWebSocket(/\/api\/ws/, (socket) => {
    const real = socket.connectToServer();
    real.onMessage((message) => {
      if (typeof message === "string" && message.includes('"event":"hello"')) {
        const hello = JSON.parse(message) as Record<string, unknown>;
        if (hello.event === "hello") {
          delete hello.features;
          delete hello.categories;
          rewritten += 1;
          socket.send(JSON.stringify(hello));
          return;
        }
      }
      socket.send(message);
    });
  });
  await connectTo(page);
  await voiceUp(page);
  expect(rewritten).toBe(1);
  // Ana is an admin from an earlier test, or becomes one now.
  await page.getByTitle("Switch server").click();
  const needsKey = await page.getByRole("menuitem", { name: "Use privilege key" }).count();
  await page.getByTitle("Switch server").click();
  if (needsKey) await redeemAdmin(page, server.privilegeKey);

  await channels(page).getByRole("button", { name: "Create text channel" }).click();
  const create = page.getByRole("dialog", { name: "Create channel" });
  const kinds = create.getByRole("radiogroup", { name: "Channel type" });
  await expect(kinds.getByRole("radio")).toHaveCount(2);
  await expect(kinds.getByRole("radio", { name: /^Text/ })).toBeVisible();
  await expect(kinds.getByRole("radio", { name: /^Voice/ })).toBeVisible();
  await expect(kinds.getByRole("radio", { name: /^Category/ })).toHaveCount(0);
  await expect(create.getByRole("combobox", { name: "Category" })).toHaveCount(0);
  await create.getByRole("button", { name: "Cancel" }).click();
  await expect(channels(page).locator(".vcategory")).toHaveCount(0);

  await openChannelMenu(page, "Lobby", "Edit channel");
  const edit = page.getByRole("dialog", { name: "Edit voice channel" });
  await expect(edit.getByLabel("Topic")).toBeVisible();
  await expect(edit.getByLabel("Description")).toHaveCount(0);
  await expect(edit.getByLabel("User limit")).toHaveCount(0);
  await expect(edit.getByRole("combobox", { name: "Category" })).toHaveCount(0);
  await shot(page, "107-voice-old-server");
  await edit.getByRole("button", { name: "Cancel" }).click();
  // No limit shows on any channel row either.
  await expect(channels(page).locator(".channel__limit")).toHaveCount(0);
});
