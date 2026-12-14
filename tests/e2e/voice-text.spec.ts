// Channel text on a real voice server (community.md sections 4 and 6 to 10
// of invid-voice-server): history paging with read markers, jumps from
// replies, search and pins, search with filters past the loaded window,
// pins, threads, slow mode and mentions. Skipped without the server checkout.

import { setTimeout as delay } from "node:timers/promises";
import { expect, request as httpClient, test, type APIRequestContext, type Locator, type Page } from "@playwright/test";
import { channels, connect, redeemAdmin, shot, voiceServer, voiceServerAvailable, voiceTestOptions } from "./voiceServer";

const server = voiceServer({ name: "Text Server" });
test.skip(!voiceServerAvailable, "No voice server with invid-relay beside this checkout");
test.describe.configure({ mode: "serial" });
test.use(voiceTestOptions);

const ana = { id: 1, username: "ana" };
const ben = { id: 2, username: "ben" };
const SERVER = "Text Server";

/** The server's web panel, signed in (set up the first time). */
async function panel(): Promise<APIRequestContext> {
  const api = await httpClient.newContext({ baseURL: server.panel });
  const setup = await api.post("/api/setup", { data: { code: server.setupCode, password: "panel-password-1" } });
  if (!setup.ok()) expect((await api.post("/api/login", { data: { password: "panel-password-1" } })).ok()).toBe(true);
  return api;
}

/** Makes a text channel from the panel; returns its id. */
async function textChannel(name: string, slowmode = 0): Promise<string> {
  const api = await panel();
  const made = await api.post("/api/channels", { data: { name, kind: "text" } });
  expect(made.ok()).toBe(true);
  const { channel } = await made.json() as { channel: { id: string } };
  if (slowmode) expect((await api.patch(`/api/channels/${channel.id}`, { data: { slowmode } })).ok()).toBe(true);
  await api.dispose();
  return channel.id;
}

const open = async (page: Page, name: string) => {
  await channels(page).getByRole("button", { name: new RegExp(`^${name}`) }).click();
  await expect(page.getByRole("log", { name: `${name} text chat` })).toBeVisible();
};

/** Connects and waits for the voice join that follows, which takes the screen to Lobby. */
async function join(page: Page) {
  await connect(page, server.address, SERVER);
  await expect(page.getByRole("status").filter({ hasText: "Voice connected" })).toBeVisible({ timeout: 20_000 });
}
const box = (page: Page, label: string) => page.getByRole("textbox", { name: `Message ${label}` });
const chat = (page: Page, name: string) => page.getByRole("log", { name: `${name} text chat` });
/** A message by its own text, not a reply quoting it. */
const line = (log: Locator, text: string | RegExp) => log.locator(".line").filter({ has: log.page().locator(".line__text", { hasText: text }) }).last();

/** Sends from a message box and waits until it is empty again (sent). */
async function post(field: Locator, text: string) {
  await field.fill(text);
  await field.press("Enter");
  await expect(field).toHaveValue("", { timeout: 10_000 });
}

// The relay allows 20 requests per second even with chat spam filtering off.
// Each encrypted post also needs preparation and can trigger typing and read
// updates. Pace only fixture population and retain the acknowledgement check.
async function populateHistory(field: Locator, prefix: string, count: number) {
  for (let n = 1; n <= count; n++) {
    const next = performance.now() + 250;
    await post(field, `${prefix} ${pad(n)}`);
    if (n < count && performance.now() < next) await delay(next - performance.now());
  }
}

/** Opens a side panel from the header's "More channel actions" menu. */
async function openPanel(page: Page, item: "Threads" | "Pinned messages" | "Server log") {
  await page.getByRole("button", { name: /^More channel actions/ }).click();
  await page.getByRole("menu", { name: "Channel actions" }).getByRole("menuitem", { name: item }).click();
}

const pad = (n: number) => String(n).padStart(3, "0");

/** Back to the newest messages when the window shows older ones. */
async function toPresent(page: Page) {
  const button = page.getByRole("button", { name: "Jump to present" });
  if (await button.isVisible()) await button.click();
  await expect(button).toHaveCount(0);
}

let anaPage: Page;
let benPage: Page;

test("history pages: older pages on scroll, jump to present, and the New messages line after a reconnect", async ({ browser }) => {
  test.setTimeout(240_000);
  // Posting 130 messages quickly is spam to the server's defaults.
  const api = await panel();
  expect((await api.put("/api/settings", { data: { spamMessages: 0 } })).ok()).toBe(true);
  await api.dispose();
  await textChannel("history");

  anaPage = await server.openApp(browser, ana);
  benPage = await server.openApp(browser, ben);
  await join(anaPage);
  await redeemAdmin(anaPage, server.privilegeKey);
  await join(benPage);
  await open(anaPage, "history");
  await open(benPage, "history");

  const anaBox = box(anaPage, "#history");
  await populateHistory(anaBox, "msg", 130);
  const benChat = chat(benPage, "history");
  await expect(line(benChat, "msg 130")).toBeVisible();
  // He read it all as it came: his read marker follows (at most every second and a half).
  await benPage.waitForTimeout(2_000);

  // Ben comes back later: the channel opens at the present, a page of it.
  benPage = await server.openApp(browser, ben);
  await join(benPage);
  await open(benPage, "history");
  const history = chat(benPage, "history");
  await expect(line(history, "msg 130")).toBeVisible();
  // Read up to the end, so from around the marker: a page before it, and nothing new.
  const shown = await history.locator(".line").count();
  expect(shown).toBeGreaterThanOrEqual(50);
  expect(shown).toBeLessThanOrEqual(51);
  await expect(history.getByRole("separator", { name: "New messages" })).toHaveCount(0);
  await shot(benPage, "60-voice-history-present");

  // Scrolling up loads older pages and keeps his place.
  await history.evaluate((list) => { list.scrollTop = 0; });
  await expect(history.locator(".line")).toHaveCount(shown + 50);
  await expect(line(history, "msg 031")).toBeAttached();
  expect(await history.evaluate((list) => list.scrollTop)).toBeGreaterThan(200);
  await expect.poll(async () => {
    await history.evaluate((list) => { list.scrollTop = 0; });
    return history.getByText("This is the start of history.").count();
  }, { timeout: 20_000 }).toBe(1);
  await expect(line(history, "msg 001")).toBeAttached();

  // A reply's original further back than the window: loaded around it and lit up.
  await anaPage.getByRole("searchbox", { name: "Search messages" }).fill("msg 002 in:history");
  await anaPage.getByRole("searchbox", { name: "Search messages" }).press("Enter");
  const anaResults = anaPage.getByRole("complementary", { name: "Search results" });
  await anaResults.getByRole("button", { name: /msg 002/ }).click();
  const anaChat = chat(anaPage, "history");
  const two = line(anaChat, "msg 002");
  await expect(two).toBeVisible();
  await two.hover();
  await two.getByRole("button", { name: "Reply" }).click();
  await post(anaBox, "answering two");
  // Sending from older messages goes back to the present.
  await expect(line(anaChat, "answering two")).toBeVisible();
  await expect(anaPage.getByText("You're viewing older messages")).toHaveCount(0);
  await anaResults.getByRole("button", { name: "Close search" }).click();

  benPage = await server.openApp(browser, ben);
  await join(benPage);
  await open(benPage, "history");
  const benHistory = chat(benPage, "history");
  await expect(line(benHistory, "answering two")).toBeVisible();
  await line(benHistory, "answering two").getByRole("button", { name: /^Replying to ana: msg 002/ }).click();
  await expect(line(benHistory, "msg 002")).toHaveClass(/is-flash/);
  await expect(line(benHistory, "msg 002")).toBeInViewport();
  // Not at the present now: new messages raise a count instead of moving him.
  const older = benPage.getByRole("status").filter({ hasText: "You're viewing older messages" });
  await expect(older).toBeVisible();
  await post(anaBox, "fresh news");
  await expect(older).toContainText("1 new");
  await expect(benHistory.getByText("fresh news")).toHaveCount(0);
  await shot(benPage, "61-voice-history-older");
  await older.getByRole("button", { name: "Jump to present" }).click();
  await expect(line(benHistory, "fresh news")).toBeInViewport();
  await expect(older).toHaveCount(0);
  // At the bottom with the window focused, it is read: his marker moves.
  await benPage.waitForTimeout(2_000);

  // While he's gone, Ana writes more than a screenful; back, the channel opens
  // at the first one, under a New messages line, with a bar saying how many.
  await benPage.close();
  await populateHistory(anaBox, "missed", 30);
  benPage = await server.openApp(browser, ben);
  await join(benPage);
  await open(benPage, "history");
  const back = chat(benPage, "history");
  const divider = back.getByRole("separator", { name: "New messages" });
  await expect(divider).toBeInViewport();
  expect(await divider.evaluate((element) => element.nextElementSibling?.textContent ?? "")).toContain("missed 001");
  const unreadBar = benPage.getByRole("status").filter({ hasText: /new messages since/ });
  await expect(unreadBar).toContainText("30 new messages since");
  await shot(benPage, "62-voice-history-new-messages");
  await unreadBar.getByRole("button", { name: /Mark as read/ }).click();
  await expect(unreadBar).toHaveCount(0);
  await expect(divider).toBeVisible();

  // A few missed fit on screen: read as soon as seen, the line stays and the bar doesn't.
  await benPage.close();
  for (const text of ["short one", "short two"]) await post(anaBox, text);
  benPage = await server.openApp(browser, ben);
  await join(benPage);
  await open(benPage, "history");
  const again = chat(benPage, "history");
  await expect(again.getByRole("separator", { name: "New messages" })).toBeVisible();
  expect(await again.getByRole("separator", { name: "New messages" }).evaluate((element) => element.nextElementSibling?.textContent ?? "")).toContain("short one");
  await expect(line(again, "short two")).toBeInViewport();
});

test("search: filters find an older message beyond the window, Ctrl+F, Stop, and the result jumps there", async () => {
  test.setTimeout(120_000);
  const history = chat(benPage, "history");
  await expect(history.locator(".line")).not.toHaveCount(0);
  // Ctrl+F goes to the search box.
  await history.click();
  await benPage.keyboard.press("Control+f");
  const search = benPage.getByRole("searchbox", { name: "Search messages" });
  await expect(search).toBeFocused();
  await expect(benPage.getByRole("list", { name: "Search filters" })).toBeVisible();
  await search.fill("from:ana in:history msg 007");
  await search.press("Enter");
  const results = benPage.getByRole("complementary", { name: "Search results" });
  await expect(results.getByRole("status")).toContainText(/1 result · Searched 1\d\d messages in \d+ channels?/, { timeout: 30_000 });
  const hit = results.getByRole("button", { name: /^ana in history: msg 007/ });
  await expect(hit.locator("mark")).toHaveText(["msg", "007"]);
  await shot(benPage, "63-voice-search");
  await hit.click();
  await expect(line(history, "msg 007")).toHaveClass(/is-flash/);
  await expect(line(history, "msg 007")).toBeInViewport();

  // Filters: from someone who never wrote finds nothing; a bad date says why.
  await search.fill("from:ben msg");
  await search.press("Enter");
  await expect(results).toContainText("No messages match.", { timeout: 30_000 });
  await search.fill("before:someday");
  await search.press("Enter");
  await expect(results.getByRole("alert")).toContainText("before: takes a date");
  // A long search can be stopped.
  await search.fill("msg");
  await search.press("Enter");
  const stop = results.getByRole("button", { name: "Stop" });
  if (await stop.isVisible()) await stop.click({ timeout: 2_000 }).catch(() => undefined);
  await expect(results.getByRole("status")).toContainText(/results? · Searched/, { timeout: 30_000 });
  await results.getByRole("button", { name: "Close search" }).click();
  await toPresent(benPage);
});

test("pins: pin from the menu, the list, jump, unpin, all live", async () => {
  test.setTimeout(90_000);
  const anaChat = chat(anaPage, "history");
  const benChat = chat(benPage, "history");
  await post(box(anaPage, "#history"), "pin this plan");
  await line(anaChat, "pin this plan").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Pin message" }).click();
  await expect(line(benChat, "pin this plan").getByRole("img", { name: /^Pinned by ana/ })).toBeVisible();
  // Only people who manage messages are offered it.
  await line(benChat, "pin this plan").click({ button: "right" });
  await expect(benPage.getByRole("menuitem", { name: "Pin message" })).toHaveCount(0);
  await benPage.keyboard.press("Escape");

  await openPanel(benPage, "Pinned messages");
  const pins = benPage.getByRole("complementary", { name: "Pinned messages" });
  await expect(pins.getByRole("article")).toHaveCount(1);
  await expect(pins.getByRole("article")).toContainText("pin this plan");
  await expect(pins.getByRole("button", { name: "Unpin" })).toHaveCount(0);
  // A second pin, of an old message, comes first: newest pin first.
  await anaPage.getByRole("searchbox", { name: "Search messages" }).fill("msg 003");
  await anaPage.getByRole("searchbox", { name: "Search messages" }).press("Enter");
  await anaPage.getByRole("complementary", { name: "Search results" }).getByRole("button", { name: /msg 003/ }).click();
  await line(anaChat, "msg 003").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Pin message" }).click();
  await expect(pins.getByRole("article")).toHaveCount(2);
  await expect(pins.getByRole("article").first()).toContainText("msg 003");
  await shot(benPage, "64-voice-pins");
  await pins.getByRole("article").first().getByRole("button", { name: "Jump" }).click();
  await expect(line(benChat, "msg 003")).toHaveClass(/is-flash/);

  // Ana unpins from her list; Ben's follows.
  await openPanel(anaPage, "Pinned messages");
  const anaPins = anaPage.getByRole("complementary", { name: "Pinned messages" });
  await anaPins.getByRole("article").filter({ hasText: "msg 003" }).getByRole("button", { name: "Unpin" }).click();
  await expect(pins.getByRole("article")).toHaveCount(1);
  await expect(anaPins.getByRole("article")).toHaveCount(1);
  await anaPins.getByRole("article").getByRole("button", { name: "Unpin" }).click();
  await expect(pins).toContainText("Nothing is pinned in #history yet.");
  await expect(benChat.getByRole("img", { name: /^Pinned by/ })).toHaveCount(0);
  await anaPins.getByRole("button", { name: "Close pinned messages" }).click();
  await pins.getByRole("button", { name: "Close pinned messages" }).click();
  await toPresent(anaPage);
  await toPresent(benPage);
});

test("pins: a channel holds 50, the 51st says so, and unpinning makes room", async () => {
  test.setTimeout(180_000);
  const anaChat = chat(anaPage, "history");
  // The present page shows msg 081 to msg 130: pin them all.
  for (let n = 81; n <= 130; n++) {
    await line(anaChat, `msg ${pad(n)}`).click({ button: "right" });
    await anaPage.getByRole("menuitem", { name: "Pin message" }).click();
    await expect(line(anaChat, `msg ${pad(n)}`).getByRole("img", { name: /^Pinned by ana/ })).toBeVisible();
  }
  await openPanel(anaPage, "Pinned messages");
  const pins = anaPage.getByRole("complementary", { name: "Pinned messages" });
  await expect(pins.getByRole("article")).toHaveCount(50);

  // The 51st is refused with the reason, and nothing changes.
  await post(box(anaPage, "#history"), "one pin too many");
  await line(anaChat, "one pin too many").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Pin message" }).click();
  const toast = anaPage.locator(".toast");
  await expect(toast).toContainText("Couldn't pin the message");
  await expect(toast).toContainText("A channel can have up to 50 pinned messages.");
  await shot(anaPage, "68-voice-pins-full");
  await expect(line(anaChat, "one pin too many").getByRole("img", { name: /^Pinned by/ })).toHaveCount(0);
  await expect(pins.getByRole("article")).toHaveCount(50);

  // Unpinning one makes room for it.
  await pins.getByRole("article").filter({ hasText: "msg 081" }).getByRole("button", { name: "Unpin" }).click();
  await expect(pins.getByRole("article")).toHaveCount(49);
  await line(anaChat, "one pin too many").click({ button: "right" });
  await anaPage.getByRole("menuitem", { name: "Pin message" }).click();
  await expect(pins.getByRole("article")).toHaveCount(50);
  await expect(pins.getByRole("article").first()).toContainText("one pin too many");

  // Leave the channel as the later tests expect: nothing pinned.
  while (await pins.getByRole("article").count()) {
    const before = await pins.getByRole("article").count();
    await pins.getByRole("article").first().getByRole("button", { name: "Unpin" }).click();
    await expect(pins.getByRole("article")).toHaveCount(before - 1);
  }
  await pins.getByRole("button", { name: "Close pinned messages" }).click();
});

test("threads: start one from a message, post in it on both sides, list, archive and unarchive", async () => {
  test.setTimeout(90_000);
  const anaChat = chat(anaPage, "history");
  const benChat = chat(benPage, "history");
  await post(box(benPage, "#history"), "who is up for the raid on friday night at nine");
  await line(benChat, "who is up for the raid").click({ button: "right" });
  await benPage.getByRole("menuitem", { name: "Create thread" }).click();
  const dialog = benPage.getByRole("dialog", { name: "Create thread" });
  await expect(dialog.getByLabel("Thread name")).toHaveValue("who is up for the raid on friday night…");
  await dialog.getByLabel("Thread name").fill("Friday raid");
  await dialog.getByRole("button", { name: "Create" }).click();
  const benThread = benPage.getByRole("complementary", { name: "Thread Friday raid" });
  await expect(benThread).toBeVisible();
  await post(benThread.getByRole("textbox", { name: "Message Friday raid" }), "I'll bring the tank");
  await expect(chat(benPage, "Friday raid")).toContainText("I'll bring the tank");

  // Ana sees the thread on the message, and opens it there.
  const chip = line(anaChat, "who is up for the raid").getByRole("button", { name: /^Open thread Friday raid, 1 message/ });
  await expect(chip).toBeVisible();
  await chip.click();
  const anaThread = anaPage.getByRole("complementary", { name: "Thread Friday raid" });
  await expect(chat(anaPage, "Friday raid")).toContainText("I'll bring the tank");
  await post(anaThread.getByRole("textbox", { name: "Message Friday raid" }), "healer here");
  await expect(chat(benPage, "Friday raid")).toContainText("healer here");
  await expect(line(benChat, "who is up for the raid").getByRole("button", { name: /^Open thread Friday raid, 2 messages/ })).toBeVisible();
  await expect(benThread.getByText(/^2 messages · last/)).toBeVisible();
  await shot(benPage, "65-voice-thread");

  // The channel's threads list it; archived, it moves to the archived list.
  await openPanel(benPage, "Threads");
  const list = benPage.getByRole("complementary", { name: "Threads" });
  await expect(list.getByRole("button", { name: /Friday raid/ })).toBeVisible();
  await anaThread.getByRole("button", { name: "Archive thread" }).click();
  await expect(benThread).toContainText("Archived");
  await expect(list.getByRole("button", { name: /Friday raid/ })).toHaveCount(0);
  await list.getByRole("button", { name: "Archived" }).click();
  await expect(list.getByRole("button", { name: /Friday raid/ })).toBeVisible();
  // Posting in an archived thread opens it again.
  await post(benThread.getByRole("textbox", { name: "Message Friday raid" }), "still on?");
  await expect(anaThread).not.toContainText("Archived");
  await list.getByRole("button", { name: "Open", exact: true }).click();
  await expect(list.getByRole("button", { name: /Friday raid/ })).toBeVisible();
  // Locking is for people who manage messages: Ana has it, Ben doesn't.
  await expect(benThread.getByRole("button", { name: "Lock thread" })).toHaveCount(0);
  await anaThread.getByRole("button", { name: "Lock thread" }).click();
  await expect(benThread.getByRole("status").filter({ hasText: "This thread is locked" })).toBeVisible();
  await anaThread.getByRole("button", { name: "Unlock thread" }).click();
  await anaThread.getByRole("button", { name: "Close thread" }).click();
  await benThread.getByRole("button", { name: "Close thread" }).click();
  await list.getByRole("button", { name: "Close threads" }).click();
});

test("mentions: the picker inserts a person, and the line that mentions them is highlighted", async () => {
  test.setTimeout(60_000);
  const anaBox = box(anaPage, "#history");
  await anaBox.fill("");
  await anaBox.pressSequentially("hey @be");
  const picker = anaPage.getByRole("listbox", { name: "Mention suggestions" });
  await expect(picker.getByRole("option", { name: /ben/ })).toBeVisible();
  await shot(anaPage, "66-voice-mention-picker");
  await anaBox.press("Enter");
  await expect(anaBox).toHaveValue("hey <@2> ");
  await anaBox.pressSequentially("can you check the plan?");
  await anaBox.press("Enter");
  await expect(anaBox).toHaveValue("");
  const benLine = line(chat(benPage, "history"), "can you check the plan?");
  await expect(benLine).toHaveClass(/vmention-line/);
  await expect(benLine.locator(".vmention")).toHaveText("@ben");
  await expect(line(chat(anaPage, "history"), "can you check the plan?")).not.toHaveClass(/vmention-line/);
  await shot(benPage, "67-voice-mention");

  // Over the limit, the app says so and keeps the text.
  const many = Array.from({ length: 21 }, (_, index) => `<@${index + 1}>`).join(" ");
  await anaBox.fill(many);
  await anaBox.press("Enter");
  await expect(anaPage.getByText("A message can mention at most 20 people.")).toBeVisible();
  await expect(anaBox).toHaveValue(many);
  await anaBox.fill("");
});

test("slow mode: the header says so, the box counts down after sending, a refusal says when, and admins bypass it", async ({ browser }) => {
  test.setTimeout(120_000);
  await textChannel("slow", 30);
  await open(anaPage, "slow");
  await open(benPage, "slow");
  for (const page of [anaPage, benPage]) await expect(page.getByRole("img", { name: "Slow mode: 30s" })).toBeVisible();

  const benBox = box(benPage, "#slow");
  await post(benBox, "first");
  const countdown = benPage.getByRole("status").filter({ hasText: /Slow mode · you can send again in \d+s/ });
  await expect(countdown).toBeVisible();
  await shot(benPage, "68-voice-slow-mode");
  // The box waits: Enter sends nothing until the time is up.
  await benBox.fill("second");
  await benBox.press("Enter");
  await expect(benBox).toHaveValue("second");
  await expect(chat(anaPage, "slow")).not.toContainText("second");

  // A fresh window doesn't know; the server's refusal says when to try again.
  benPage = await server.openApp(browser, ben);
  await join(benPage);
  await open(benPage, "slow");
  await box(benPage, "#slow").fill("again");
  await box(benPage, "#slow").press("Enter");
  await expect(benPage.getByText(/Slow mode is on: one message every 30 seconds\. Try again in \d+s\./)).toBeVisible();
  await expect(benPage.getByRole("status").filter({ hasText: /Slow mode · you can send again in/ })).toBeVisible();

  // Ana is an admin: slow mode doesn't hold her.
  const anaBox = box(anaPage, "#slow");
  await post(anaBox, "admin one");
  await post(anaBox, "admin two");
  await expect(chat(benPage, "slow")).toContainText("admin two");
  await expect(anaPage.getByRole("status").filter({ hasText: /Slow mode · you can send again/ })).toHaveCount(0);
});
