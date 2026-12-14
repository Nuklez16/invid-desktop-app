import { routeRecord } from "./previewEngine";
// The polish round on top of the Modes design, against a real voice server
// (see voiceServer.ts): the typing line, reply lines with a picture or file,
// the muted server log's count, the Members panel, a category's custom icon, Channel
// info's layout, the direct message box beside the voice one, and the spacing of
// people in a channel. Dragging channels upward is in voice-modes.spec.ts.
// Each test opens its own windows, so any one runs alone with -g.

import { expect, request as httpClient, test, type APIRequestContext, type Browser, type Locator, type Page } from "@playwright/test";
import { channels, person, redeemAdmin, shot, voiceServer, voiceServerAvailable, voiceTestOptions, type TestUser } from "./voiceServer";

const SERVER = "Polish Server";
const server = voiceServer({ name: SERVER, independentPages: true });
test.skip(!voiceServerAvailable, "No voice server with invid-relay beside this checkout");
test.use(voiceTestOptions);

const ana = { id: 1, username: "ana" };
const ben = { id: 2, username: "ben" };
const dana = { id: 4, username: "dana" };
const eve = { id: 5, username: "eve" };
const fay = { id: 6, username: "fay" };
const gus = { id: 7, username: "gus" };

const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");
/** Enough of a WAV for the server to take it as a sound. */
const WAV = Buffer.concat([Buffer.from("RIFF"), Buffer.from([36, 0, 0, 0]), Buffer.from("WAVEfmt "), Buffer.alloc(32)]);

const voiceUp = (page: Page) => expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
const channel = (page: Page, name: string) => channels(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });
const categoryToggle = (page: Page, name: string) => channels(page).getByRole("button", { name, exact: true });
const more = (page: Page) => page.getByRole("button", { name: /^More channel actions/ });

async function panel(): Promise<APIRequestContext> {
  const api = await httpClient.newContext({ baseURL: server.panel });
  const setup = await api.post("/api/setup", { data: { code: server.setupCode, password: "panel-password-1" } });
  if (!setup.ok()) expect((await api.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  return api;
}

async function makeChannel(name: string, kind: "text" | "voice", extra: Record<string, unknown> = {}): Promise<string> {
  const api = await panel();
  const made = await api.post("/api/channels", { data: { name, kind, ...extra } });
  expect(made.ok(), await made.text()).toBe(true);
  const { channel: created } = await made.json() as { channel: { id: string } };
  await api.dispose();
  return created.id;
}

async function makeCategory(name: string, icon = "folder"): Promise<string> {
  const api = await panel();
  const made = await api.post("/api/categories", { data: { name, icon } });
  expect(made.ok(), await made.text()).toBe(true);
  const { category } = await made.json() as { category: { id: string } };
  await api.dispose();
  return category.id;
}

async function connectTo(page: Page) {
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await page.getByTitle("Switch server").click();
  await page.getByRole("menuitem", { name: "Connect to a server…" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect to a voice server" });
  await dialog.getByLabel("Server address").fill(server.address);
  await dialog.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("region", { name: SERVER })).toBeVisible();
}

async function online(browser: Browser, user: TestUser, init?: () => void): Promise<Page> {
  const page = await server.openApp(browser, user, init ? { init } : {});
  await connectTo(page);
  await voiceUp(page);
  return page;
}

async function admin(browser: Browser): Promise<Page> {
  const page = await online(browser, ana);
  await page.getByTitle("Switch server").click();
  await expect(page.getByRole("menu", { name: "Voice servers" })).toBeVisible();
  const needsKey = await page.getByRole("menuitem", { name: "Use privilege key" }).count();
  await page.getByTitle("Switch server").click();
  await expect(page.getByRole("menu", { name: "Voice servers" })).toHaveCount(0);
  if (needsKey) await redeemAdmin(page, server.privilegeKey);
  await expect(channels(page).getByRole("button", { name: "Create text channel" })).toBeVisible();
  return page;
}

async function channelAction(page: Page, item: "Threads" | "Pinned messages" | "Server log") {
  await more(page).click();
  await page.getByRole("menu", { name: "Channel actions" }).getByRole("menuitem", { name: new RegExp(`^${item}`) }).click();
}

const box = (page: Page, label: string) => page.getByRole("textbox", { name: `Message ${label}` });
const chat = (page: Page, name: string) => page.getByRole("log", { name: `${name} text chat` });
const line = (log: Locator, text: string | RegExp) => log.locator(".line").filter({ has: log.page().locator(".line__text", { hasText: text }) }).last();

async function post(field: Locator, text: string) {
  await field.fill(text);
  await field.press("Enter");
  await expect(field).toHaveValue("", { timeout: 10_000 });
}

test("typing: the typist's own line stays empty while the other person sees them typing", async ({ browser }) => {
  test.setTimeout(90_000);
  const anaPage = await online(browser, ana);
  const benPage = await online(browser, ben);
  await channel(anaPage, "Lobby").click();
  await channel(benPage, "Lobby").click();
  await box(benPage, "Lobby").pressSequentially("gg wp ", { delay: 40 });
  await expect(anaPage.locator(".vtyping")).toContainText("ben is typing…");
  await expect(benPage.locator(".vtyping")).toBeEmpty();
  await expect(benPage.locator(".vtyping")).not.toContainText("typing");
  await expect(anaPage.locator(".vtyping")).toBeEmpty({ timeout: 15_000 });
  await expect(benPage.locator(".vtyping")).toBeEmpty();
});

test("reply line: a picture shows its thumbnail beside the avatar and a one-line snippet; a file shows a glyph", async ({ browser }) => {
  test.setTimeout(120_000);
  const anaPage = await online(browser, ana);
  const benPage = await online(browser, ben);
  await channel(anaPage, "Lobby").click();
  await channel(benPage, "Lobby").click();
  const anaChat = chat(anaPage, "Lobby");
  const benChat = chat(benPage, "Lobby");

  const files = anaPage.getByLabel("Choose images, videos or sounds");
  await files.setInputFiles({ name: "clutch.png", mimeType: "image/png", buffer: PNG });
  await expect(anaPage.getByRole("list", { name: "Attachments" }).locator("li.is-ready")).toHaveCount(1);
  await post(box(anaPage, "Lobby"), "look at this picture with a very long caption that goes on and on and on so the reply line has to cut it short somewhere before the end of the row, surely, at this width");
  await expect(line(benChat, "look at this picture").getByRole("img", { name: "clutch.png" })).toBeVisible();
  await files.setInputFiles({ name: "beep.wav", mimeType: "audio/wav", buffer: WAV });
  await expect(anaPage.getByRole("list", { name: "Attachments" }).locator("li.is-ready")).toHaveCount(1);
  await anaPage.getByRole("textbox", { name: "Message Lobby" }).press("Enter");
  await expect(anaChat.locator(".line").last()).not.toContainText("look at this");

  const reply = async (target: Locator, answer: string) => {
    await target.hover();
    await target.getByRole("toolbar", { name: "Message actions" }).getByRole("button", { name: "Reply" }).click();
    await post(box(benPage, "Lobby"), answer);
  };
  await reply(line(benChat, /look at this picture/), "nice one");
  const picReply = line(benChat, "nice one").locator(".line__reply");
  await expect(picReply.locator(".line__reply-thumb img")).toBeVisible();
  await expect(picReply.locator(".avatar img")).toBeVisible();
  await expect(picReply.locator(".line__reply-text")).toContainText("look at this picture");
  const textBox = (await picReply.locator(".line__reply-text").boundingBox())!;
  const lineHeight = await picReply.locator(".line__reply-text").evaluate((element) => parseFloat(getComputedStyle(element).lineHeight) || 20);
  expect(textBox.height).toBeLessThan(lineHeight * 1.6);
  expect((await picReply.boundingBox())!.height).toBeLessThan(40);
  await shot(benPage, "polish-reply-picture");

  // The sound has no text: the reply says so and shows a glyph, not a picture.
  await reply(benChat.locator(".line").filter({ hasText: "beep.wav" }).last(), "and the sound");
  const fileReply = line(benChat, "and the sound").locator(".line__reply");
  await expect(fileReply.locator(".line__reply-thumb .icon")).toBeVisible();
  await expect(fileReply.locator(".line__reply-thumb img")).toHaveCount(0);
  await expect(fileReply.locator(".avatar img")).toBeVisible();
  await shot(benPage, "polish-reply-file");
});

test("muted server log: nothing counts while muted, nor after unmuting, nor after switching channels", async ({ browser }) => {
  test.setTimeout(150_000);
  await makeChannel("log-other", "text");
  const anaPage = await online(browser, ana);
  const benPage = await online(browser, ben);
  await channel(anaPage, "Lobby").click();

  const cycle = async () => {
    await benPage.getByRole("button", { name: "Leave voice" }).click();
    await expect(benPage.getByRole("button", { name: "Join voice" })).toBeVisible();
    await channel(benPage, "Lobby").dblclick();
    await expect(benPage.getByRole("button", { name: "Leave voice" })).toBeVisible({ timeout: 20_000 });
  };
  await channel(benPage, "Lobby").click();
  await cycle();
  await expect(more(anaPage)).toHaveAccessibleName(/^More channel actions, \d+ new in the server log$/, { timeout: 20_000 });

  // Mute with the unread entries still there: the count goes and stays gone.
  await channelAction(anaPage, "Server log");
  const log = anaPage.getByRole("complementary", { name: "Server log" });
  await log.getByRole("button", { name: "Server log options" }).click();
  await log.getByRole("menu", { name: "Server log options" }).getByRole("menuitem", { name: "Mute the feed" }).click();
  await log.getByRole("button", { name: "Close the server log" }).click();
  await expect(log).toHaveCount(0);
  await cycle();
  await channel(anaPage, "log-other").click();
  await expect(more(anaPage)).toHaveAccessibleName("More channel actions");
  await expect(anaPage.locator(".vbadge")).toHaveCount(0);
  await more(anaPage).click();
  await expect(anaPage.getByRole("menu", { name: "Channel actions" }).getByRole("menuitem", { name: "Server log", exact: true })).toBeVisible();
  await anaPage.keyboard.press("Escape");

  // Unmuting does not bring the earlier entries back; reading and switching channel doesn't either.
  await channelAction(anaPage, "Server log");
  await log.getByRole("button", { name: "Server log options" }).click();
  await log.getByRole("menu", { name: "Server log options" }).getByRole("menuitem", { name: "Unmute the feed" }).click();
  await log.getByRole("button", { name: "Close the server log" }).click();
  await expect(log).toHaveCount(0);
  await expect(more(anaPage)).toHaveAccessibleName("More channel actions");
  await channel(anaPage, "Lobby").click();
  await expect(more(anaPage)).toHaveAccessibleName("More channel actions");
  await channelAction(anaPage, "Server log");
  await expect(log).toBeVisible();
  await log.getByRole("button", { name: "Close the server log" }).click();
  await channel(anaPage, "log-other").click();
  await expect(more(anaPage)).toHaveAccessibleName("More channel actions");
  await expect(anaPage.locator(".vbadge")).toHaveCount(0);

  // New entries count again: one shows 1, and many show two digits.
  await benPage.getByRole("button", { name: "Leave voice" }).click();
  await expect(more(anaPage)).toHaveAccessibleName("More channel actions, 1 new in the server log", { timeout: 20_000 });
  await expect(anaPage.locator(".vbadge")).toHaveText("1");
  await shot(anaPage, "polish-badge-1");
  await channel(benPage, "Lobby").dblclick();
  for (let again = 0; again < 4; again += 1) await cycle();
  await expect(anaPage.locator(".vbadge")).toHaveText(/^\d\d$/, { timeout: 20_000 });
  await shot(anaPage, "polish-badge-2-digits");
  const badge = (await anaPage.locator(".vbadge").boundingBox())!;
  const button = (await more(anaPage).boundingBox())!;
  expect(badge.x + badge.width / 2).toBeGreaterThan(button.x + button.width - 6);
});

test("Members: groups by presence that follow people live, search, grouping by role, a menu for the offline, and a remembered choice", async ({ browser }) => {
  test.setTimeout(180_000);
  const anaPage = await admin(browser);
  const danaPage = await online(browser, dana);
  const evePage = await online(browser, eve);
  const fayPage = await online(browser, fay);
  await fayPage.close();
  await channel(anaPage, "Lobby").click();

  const membersButton = anaPage.getByRole("button", { name: "Members", exact: true });
  await membersButton.click();
  const list = anaPage.getByRole("complementary", { name: "Members" });
  await expect(list).toBeVisible();
  await expect(membersButton).toHaveAttribute("aria-pressed", "true");
  await expect(list).toContainText(/\d+ online · \d+ members/);
  const group = (name: string) => list.getByRole("region", { name: new RegExp(`^${name} — \\d+$`) });
  const row = (name: string) => list.getByRole("button", { name: new RegExp(`^${name}\\b`) });
  await expect(group("Online").getByRole("heading")).toHaveText(/^Online — \d+$/);
  await expect(group("Online").getByRole("button", { name: /^ana \(you\)/ })).toBeVisible();
  await expect(group("Online").getByRole("button", { name: /^dana/ })).toBeVisible();
  await expect(group("Online").getByRole("button", { name: /^eve/ })).toBeVisible();
  await expect(group("Offline").getByRole("button", { name: /^fay/ })).toBeVisible({ timeout: 20_000 });
  await expect(group("Offline").getByRole("button", { name: /^fay/ })).toContainText("Last seen");
  const count = async (name: string) => Number((await group(name).getByRole("heading").textContent())!.replace(/\D/g, ""));
  expect(await count("Online")).toBe(await group("Online").getByRole("listitem").count());
  expect(await count("Offline")).toBe(await group("Offline").getByRole("listitem").count());
  const danaRow = group("Online").getByRole("button", { name: /^dana/ });
  await expect(danaRow).toContainText("In Lobby");
  await danaPage.getByRole("button", { name: "Leave voice" }).click();
  await expect(danaRow).toContainText("Online, not in a channel");
  await shot(anaPage, "polish-members");

  // Search keeps matching names; grouping by role puts Admins first and the choice is remembered.
  const search = list.getByRole("searchbox", { name: "Search members" });
  await search.fill("DAN");
  await expect(list.getByRole("button", { name: /^dana/ })).toBeVisible();
  await expect(list.getByRole("button", { name: /^eve/ })).toHaveCount(0);
  await search.fill("nobody-at-all");
  await expect(list).toContainText("No members match.");
  await search.fill("");
  await list.getByRole("button", { name: "Role", exact: true }).click();
  await expect(list.getByRole("button", { name: "Role", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(group("No role").getByRole("button", { name: /^dana/ })).toBeVisible();
  expect(await anaPage.evaluate(() => JSON.parse(localStorage.getItem("invid.voice.prefs") ?? "{}").membersGroup)).toBe("role");
  await list.getByRole("button", { name: "Status", exact: true }).click();

  await channel(danaPage, "Lobby").dblclick();
  await voiceUp(danaPage);
  await expect(danaRow).toContainText("In Lobby");
  // Someone going away moves to Idle, with their message, and back.
  await person(danaPage, "dana").click();
  await danaPage.getByRole("menuitem", { name: "Set away" }).click();
  await danaPage.getByLabel("Away message (optional)").fill("brb");
  await danaPage.getByRole("dialog").getByRole("button", { name: "Go away" }).click();
  await expect(group("Idle").getByRole("button", { name: /^dana/ })).toBeVisible();
  await expect(group("Idle")).toContainText("brb");
  await expect(group("Online").getByRole("button", { name: /^dana/ })).toHaveCount(0);
  await person(danaPage, "dana").click();
  await danaPage.getByRole("menuitem", { name: "Come back" }).click();
  await expect(group("Online").getByRole("button", { name: /^dana/ })).toBeVisible();

  // Disconnecting moves them to Offline with a Last seen line.
  await evePage.close();
  await expect(group("Offline").getByRole("button", { name: /^eve/ })).toBeVisible({ timeout: 20_000 });
  await expect(group("Offline").getByRole("button", { name: /^eve/ })).toContainText("Last seen");
  await expect(group("Online").getByRole("button", { name: /^eve/ })).toHaveCount(0);

  // A person nobody has seen before appears as they connect.
  await expect(row("gus")).toHaveCount(0);
  const gusPage = await online(browser, gus);
  await expect(group("Online").getByRole("button", { name: /^gus/ })).toBeVisible({ timeout: 20_000 });

  // The offline person's menu has what the server does for people who aren't there.
  await row("eve").click({ button: "right" });
  const menu = anaPage.getByRole("menu");
  await expect(menu.getByRole("menuitem", { name: "View profile" })).toBeVisible();
  for (const hidden of ["Kick", "Poke…", "Move to my channel", "Client info", "Server mute"]) {
    await expect(menu.getByRole("menuitem", { name: hidden, exact: true })).toHaveCount(0);
  }
  await expect(menu.getByRole("menuitem", { name: "Ban", exact: false })).toBeVisible();
  await anaPage.keyboard.press("Escape");
  // An online person's has them.
  await row("gus").click({ button: "right" });
  await expect(anaPage.getByRole("menuitem", { name: "Kick", exact: true })).toBeVisible();
  await anaPage.keyboard.press("Escape");

  // A ban takes them off the list at once.
  const api = await panel();
  expect((await api.post(`/api/members/${gus.id}/ban`, { data: { reason: "e2e" } })).ok()).toBe(true);
  await expect(row("gus")).toHaveCount(0, { timeout: 20_000 });
  expect((await api.delete(`/api/bans/${gus.id}`)).ok()).toBe(true);
  await api.dispose();
  await gusPage.close();

  // The choice is remembered across channels, and the panel and Channel info take each other's place.
  await channel(anaPage, "Lobby").click();
  await expect(list).toBeVisible();
  await anaPage.getByRole("button", { name: "Channel info", exact: true }).click();
  await expect(list).toHaveCount(0);
  await expect(anaPage.getByRole("complementary", { name: "Channel info" })).toBeVisible();
  await membersButton.click();
  await expect(list).toBeVisible();
  await expect(anaPage.getByRole("complementary", { name: "Channel info" })).toHaveCount(0);
  await expect(anaPage.getByRole("button", { name: "Channel info", exact: true })).toHaveAttribute("aria-pressed", "false");
  await makeChannel("users-other", "text");
  await channel(anaPage, "users-other").click();
  await expect(list).toBeVisible();
  await membersButton.click();
  await expect(list).toHaveCount(0);
  await channel(anaPage, "Lobby").click();
  await expect(list).toHaveCount(0);
});

test("Members: absent on a server without the feature", async ({ browser }) => {
  test.setTimeout(90_000);
  const page = await server.openApp(browser, ana);
  routeRecord(page, message => {
    const hello = JSON.parse(message);
    if (hello.event !== "hello") return message;
    delete hello.features;
    return JSON.stringify(hello);
  });
  await connectTo(page);
  await voiceUp(page);
  await more(page).click();
  await expect(page.getByRole("menu", { name: "Channel actions" }).getByRole("menuitem", { name: "Threads" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Members", exact: true })).toHaveCount(0);
});

test("category image: a custom icon from the panel shows in the sidebar and goes when removed", async ({ browser }) => {
  test.setTimeout(120_000);
  const id = await makeCategory("Iconic", "emoji_events");
  await makeChannel("iconic-chat", "text", { categoryId: id });
  const anaPage = await admin(browser);
  const toggle = categoryToggle(anaPage, "Iconic");
  await expect(toggle.locator(".icon").first()).toHaveText("emoji_events");
  await expect(toggle.locator("img.vcategory__image")).toHaveCount(0);

  const api = await panel();
  const set = await api.put(`/api/categories/${id}/image`, { data: { data: PNG.toString("base64") } });
  expect(set.ok(), await set.text()).toBe(true);
  await expect(toggle.locator("img.vcategory__image")).toBeVisible();
  await expect.poll(() => toggle.locator("img.vcategory__image").evaluate((image: HTMLImageElement) => image.naturalWidth)).toBeGreaterThan(0);
  await expect(toggle.locator(".icon").first()).not.toHaveText("emoji_events");
  await shot(anaPage, "polish-category-image");

  await toggle.click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Edit category" }).click();
  const edit = anaPage.getByRole("dialog", { name: "Edit category" });
  await expect(edit).toContainText("This category uses a custom icon set in the server's panel.");
  await shot(anaPage, "polish-category-edit");
  await edit.getByRole("button", { name: "Cancel" }).click();

  const removed = await api.delete(`/api/categories/${id}/image`);
  expect(removed.ok(), await removed.text()).toBe(true);
  await api.dispose();
  await expect(toggle.locator("img.vcategory__image")).toHaveCount(0);
  await expect(toggle.locator(".icon").first()).toHaveText("emoji_events");
  await toggle.click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Edit category" }).click();
  await expect(anaPage.getByRole("dialog", { name: "Edit category" })).not.toContainText("custom icon");
});

test("channel info: the title is padded and every section runs the panel's full width", async ({ browser }) => {
  test.setTimeout(90_000);
  const anaPage = await online(browser, ana);
  await channel(anaPage, "Lobby").click();
  await anaPage.getByRole("button", { name: "Channel info", exact: true }).click();
  const info = anaPage.getByRole("complementary", { name: "Channel info" });
  await expect(info).toBeVisible();
  await expect(info.locator(".vinfo__row").filter({ hasText: "Screen sharing" })).toContainText("On");
  await expect(info).not.toContainText("fps");
  const geometry = await info.evaluate((aside) => {
    const scroll = aside.querySelector<HTMLElement>(".details__scroll")!;
    const style = getComputedStyle(scroll);
    const inner = scroll.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    const panel = aside.getBoundingClientRect();
    const title = aside.querySelector("h2")!.getBoundingClientRect();
    return {
      inner,
      padding: [parseFloat(style.paddingLeft), parseFloat(style.paddingRight)],
      sections: [...aside.querySelectorAll<HTMLElement>(".details__scroll > section")].map((section) => Math.round(section.getBoundingClientRect().width * 10) / 10),
      titleOffset: title.left - panel.left,
    };
  });
  expect(geometry.sections.length).toBeGreaterThan(2);
  for (const width of geometry.sections) expect(Math.abs(width - geometry.inner)).toBeLessThanOrEqual(1);
  expect(geometry.titleOffset).toBeGreaterThanOrEqual(12);
  await shot(anaPage, "polish-channel-info");
});

test("people in a voice channel keep a gap between their rows", async ({ browser }) => {
  test.setTimeout(90_000);
  const anaPage = await online(browser, ana);
  await online(browser, ben);
  await expect(person(anaPage, "ben")).toBeVisible();
  const a = (await person(anaPage, "ana").boundingBox())!;
  const b = (await person(anaPage, "ben").boundingBox())!;
  const [top, bottom] = a.y < b.y ? [a, b] : [b, a];
  expect(bottom.y - (top.y + top.height)).toBeGreaterThanOrEqual(4);
  await shot(anaPage, "polish-voice-people");
});

test("direct messages: no hint, the box is the voice box's height, grouped lines align, and composer states look right", async ({ browser }) => {
  test.setTimeout(120_000);
  const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
  const lockjaw = { id: 9, username: "lockjaw", avatar: null, presence: "online" };
  const me = { id: 1, username: "ana", avatar: null, presence: "online" };
  const messages = [
    { id: 1, message: "first thing", senderId: 9, senderUsername: "lockjaw", createdAt: minutesAgo(3), type: "user", reactions: {} },
    { id: 2, message: "second thing right after", senderId: 9, senderUsername: "lockjaw", createdAt: minutesAgo(2), type: "user", reactions: {} },
  ];
  const page = await server.openApp(browser, ana, {
    route: async (path, route) => {
      if (path === "/messages/conversations") {
        await route.fulfill({
          json: {
            conversations: [{
              conversationId: "dm-1", conversationName: "lockjaw", conversationType: "direct", lastMessage: "second thing right after", lastMessageAt: minutesAgo(2),
              lastMessageType: "user", lastSenderId: 9, lastSenderUsername: "lockjaw", unreadCount: 0, presence: "online", isPinned: false, isMuted: false, isArchived: false,
              hasMention: false, participants: [me, lockjaw], primaryParticipant: lockjaw,
            }],
            hasMore: false,
          },
        });
        return true;
      }
      if (path === "/messages/conversations/dm-1") {
        await route.fulfill({
          json: {
            conversationId: "dm-1", conversationName: "lockjaw", conversationType: "direct", participants: [{ ...me, isCurrentUser: true }, lockjaw], messages, hasMore: false,
            readCursors: { 1: 2, 9: 2 }, isArchived: false, isPinned: false, isMuted: false, isOwner: false, blockedEither: false, blockedByMe: false, accountDeleted: false,
            previousReadMessageId: 2, capabilities: { reactionSet: ["👍"] },
          },
        });
        return true;
      }
      if (path.startsWith("/messages/media/")) {
        await route.fulfill({ contentType: "image/png", body: PNG });
        return true;
      }
      return false;
    },
  });
  await page.getByRole("complementary", { name: "Conversations" }).getByRole("button", { name: /lockjaw/ }).click();
  const thread = page.getByRole("region", { name: "Conversation", exact: true });
  const field = thread.getByLabel("Message", { exact: true });
  await expect(thread.locator(".message")).toHaveCount(2);
  await expect(page.getByText("Enter to send")).toHaveCount(0);
  await expect(page.getByText("Shift + Enter")).toHaveCount(0);
  await expect(thread.getByRole("button", { name: "Send", exact: true })).toBeVisible();

  // Grouped lines share a left edge for their text, also while the time shows.
  const [first, second] = [thread.locator(".message").nth(0), thread.locator(".message").nth(1)];
  const left = async (message: Locator) => (await message.locator(".message__text").boundingBox())!.x;
  expect(Math.abs((await left(first)) - (await left(second)))).toBeLessThanOrEqual(0.5);
  await second.hover();
  await expect(second.locator(".message__time")).toHaveCSS("opacity", "1");
  expect(Math.abs((await left(first)) - (await left(second)))).toBeLessThanOrEqual(0.5);
  await shot(page, "polish-dm-grouped");

  // Its box has the voice text channel's height.
  const dmBox = (await thread.locator(".composer__box").boundingBox())!;
  await page.getByRole("button", { name: "Voice", exact: true }).click();
  await connectTo(page);
  await voiceUp(page);
  await channel(page, "Lobby").click();
  await expect(box(page, "Lobby")).toBeVisible();
  const voiceBox = (await page.locator(".chat__box").boundingBox())!;
  expect(Math.abs(dmBox.height - voiceBox.height)).toBeLessThanOrEqual(1);
  await page.getByRole("button", { name: "Messages", exact: true }).click();

  // The reply banner, then a photo strip with the emoji grid open.
  await second.hover();
  await second.getByRole("toolbar", { name: "Message actions" }).getByRole("button", { name: "Reply" }).click();
  await expect(thread.locator(".composer__banner")).toContainText("Replying to");
  await field.fill("answering that");
  await shot(page, "polish-dm-composer-reply");
  await thread.locator('input[type="file"]').setInputFiles({ name: "pic.png", mimeType: "image/png", buffer: PNG });
  await expect(thread.getByRole("list", { name: "Photos to send" }).getByRole("listitem")).toHaveCount(1);
  await thread.getByRole("button", { name: "Emoji", exact: true }).click();
  await shot(page, "polish-dm-composer-photo-emoji");
});
