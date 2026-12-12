import { readFileSync } from "node:fs";
import { expect, test, type Page, type Route } from "@playwright/test";

// A small in-memory stand-in for the /mobile API on Invid.au. Shapes follow
// services/dm/dmMobileThreadService.js and controllers/mobileAppController.js
// in the web checkout.
const me = { id: 1, username: "NuKleZ", avatar: null, presence: "online" };
const lockjaw = { id: 2, username: "lockjaw", avatar: "https://invid.au/uploads/avatars/lockjaw.png", presence: "online", lastSeen: "Online now" };
const snowman = { id: 3, username: "sn0wman", avatar: null, presence: "idle", lastSeen: "Idle" };
const mira = { id: 4, username: "mira", avatar: null, presence: "offline", lastSeen: "2 hours ago" };
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

function conversation(id: string, name: string, people: object[], extra: object = {}) {
  return {
    conversationId: id,
    conversationName: name,
    conversationType: people.length > 1 ? "group" : "direct",
    lastMessage: "Server is live, join when ready.",
    lastMessageAt: minutesAgo(5),
    lastMessageType: "user",
    lastSenderId: 2,
    lastSenderUsername: "lockjaw",
    unreadCount: 0,
    presence: people.length > 1 ? null : "online",
    isPinned: false,
    isMuted: false,
    isArchived: false,
    hasMention: false,
    participants: [me, ...people],
    primaryParticipant: people[0],
    ...extra,
  };
}

interface Api {
  calls: string[];
  messages: Record<string, object>[];
  pinned: boolean;
  read: boolean;
  readBody: unknown;
  uploads: { contentType: string; size: number }[];
  sent: Record<string, unknown>[];
}

// A 1x1 PNG, for profile pictures and shared photos.
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==", "base64");

async function mockApi(page: Page): Promise<Api> {
  const api: Api = {
    calls: [],
    pinned: false,
    read: false,
    readBody: null,
    uploads: [],
    sent: [],
    messages: [
      { id: 10, message: "lockjaw created the group", senderId: null, senderUsername: null, createdAt: minutesAgo(60), type: "system" },
      { id: 11, message: "Bracket is up, we're on Nuke first.", senderId: 2, senderUsername: "lockjaw", createdAt: minutesAgo(40), type: "user", reactions: {} },
      { id: 12, message: "<img src=x onerror=alert(1)>", senderId: 1, senderUsername: "NuKleZ", createdAt: minutesAgo(38), type: "user", reactions: { "🔥": { count: 1, userIds: [2] } } },
      { id: 13, message: "@NuKleZ who's free for the semi?", senderId: 3, senderUsername: "sn0wman", createdAt: minutesAgo(6), type: "user", reactions: {} },
      { id: 14, message: "Server is live, join when ready.", senderId: 2, senderUsername: "lockjaw", createdAt: minutesAgo(5), type: "user", reactions: {}, replyTo: { id: 13, senderUsername: "sn0wman", preview: "@NuKleZ who's free for the semi?" } },
    ],
  };
  let attempts = 0;
  const json = (route: Route, body: object, status = 200) => route.fulfill({ status, json: body });

  await page.route("**/uploads/avatars/**", (route) => route.fulfill({ contentType: "image/png", body: PNG }));

  await page.route("**/mobile/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname.replace("/mobile", "");
    let body: Record<string, unknown> = {};
    try {
      body = request.postDataJSON?.() ?? {};
    } catch {
      // A multipart upload, read below.
    }
    api.calls.push(`${request.method()} ${path}`);

    if (path === "/auth/login") {
      attempts += 1;
      if (attempts === 1) return json(route, { error: "Invalid credentials" }, 401);
      return json(route, { status: "TWOFA_REQUIRED", ticket: "ticket", method: "email" });
    }
    if (path === "/auth/verify-2fa") {
      expect(body).toEqual({ ticket: "ticket", code: "012345" });
      return json(route, { accessToken: "access", refreshToken: "refresh", user: me });
    }
    if (path === "/auth/refresh") return json(route, { accessToken: "access-2", refreshToken: "refresh-2" });
    if (path === "/auth/logout") return route.fulfill({ status: 204 });
    expect(request.headers().authorization).toMatch(/^Bearer access/);

    if (path === "/unread-summary") return json(route, { notificationsUnread: 2, messagesUnread: 3, total: 5 });
    if (path === "/presence/heartbeat") return json(route, { success: true });
    if (path === "/presence/offline") return json(route, { success: true });
    if (path === "/notifications") {
      return json(route, {
        items: [
          { id: 1, is_read: 0, created_at: minutesAgo(12), category: { icon: "emoji_events" }, ui: { text: "Quarterfinal scheduled for Saturday 8:00 PM", link: "/matches/1" } },
          { id: 2, is_read: 1, created_at: minutesAgo(120), category: { icon: "forum" }, ui: { text: "New reply in Map pool feedback", link: null } },
        ],
      });
    }
    if (path === "/user/NuKleZ/friends") {
      return json(route, { success: true, friends: [lockjaw, snowman, mira].map((p) => ({ ...p, avatarUrl: null })) });
    }
    if (path === "/friends/pending") {
      return json(route, { success: true, pendingRequests: [{ id: 9, username: "dez", avatarUrl: null, presence: "offline", lastSeen: "Offline", requestSent: "2 days ago", notificationId: 77 }] });
    }
    if (path === "/friends/accept") {
      expect(body).toEqual({ friendUsername: "dez", notificationId: 77 });
      return json(route, { success: true });
    }
    if (path === "/messages/compose/search-users") {
      return json(route, { users: url.searchParams.get("q") === "pra" ? [{ id: 5, username: "praxis", avatar: null, presence: "idle" }] : [] });
    }
    if (path === "/messages/compose") {
      expect(body).toMatchObject({ recipients: ["praxis"], message: "Scrim Wednesday?" });
      return json(route, { success: true, conversationId: "direct-praxis", reused: false }, 201);
    }
    if (path === "/messages/conversations") {
      if (url.searchParams.get("q") === "absent" || url.searchParams.get("filter") === "archived") {
        return json(route, { conversations: [], hasMore: false });
      }
      const last = api.messages.at(-1)!;
      return json(route, {
        conversations: [
          conversation("group-1", "ANZ Open — Div 1", [lockjaw, snowman], {
            isPinned: api.pinned,
            unreadCount: api.read ? 0 : 3,
            hasMention: !api.read,
            lastMessage: last.message,
            lastMessageId: last.id,
            lastSenderId: last.senderId,
            lastSenderUsername: last.senderUsername,
          }),
          conversation("direct-2", "mira", [mira], { presence: "offline", lastMessage: "GG! Rematch next week?", lastSenderId: 4, lastMessageAt: minutesAgo(180), isMuted: true }),
        ],
        hasMore: false,
      });
    }
    if (path === "/messages/media/upload") {
      const contentType = request.headers()["content-type"] ?? "";
      api.uploads.push({ contentType, size: request.postDataBuffer()?.length ?? 0 });
      const count = (request.postDataBuffer()?.toString("latin1").match(/name="media"/g) ?? []).length;
      return json(route, {
        success: true,
        files: Array.from({ length: count }, (_, index) => ({ url: `https://invid.au/mobile/messages/media/2026/12/07/up-${index}.png?sig=1`, type: "image" })),
      });
    }
    if (path.startsWith("/messages/media/2026/")) return route.fulfill({ contentType: "image/png", body: PNG });
    if (path === "/messages/send") {
      expect(body).toMatchObject({ conversationId: "group-1" });
      api.sent.push(body);
      const mediaUrls = (body.mediaUrls as string[]) ?? [];
      const saved = {
        id: 15 + api.sent.length - 1, message: body.message, senderId: 1, senderUsername: "NuKleZ", createdAt: new Date().toISOString(),
        clientMsgId: body.clientMsgId, type: "user", reactions: {},
        media: mediaUrls.map((url, index) => ({ url, attachmentId: 500 + index, type: "image" })),
      };
      api.messages.push(saved);
      return json(route, saved, 201);
    }
    if (path === "/messages/conversations/group-1/mark-read") {
      api.read = true;
      api.readBody = body;
      return json(route, { success: true });
    }
    if (path === "/messages/conversations/group-1/pin") {
      api.pinned = true;
      return json(route, { success: true });
    }
    if (path === "/messages/conversations/group-1/messages/11/reactions") {
      expect(body).toEqual({ emoji: "👍" });
      return json(route, { success: true, reactions: { "👍": { count: 1, userIds: [1] } } });
    }
    if (path.startsWith("/messages/conversations/")) {
      const id = path.split("/")[3];
      const group = id === "group-1";
      return json(route, {
        conversationId: id,
        conversationName: group ? "ANZ Open — Div 1" : id === "direct-2" ? "mira" : "praxis",
        conversationType: group ? "group" : "direct",
        participants: group
          ? [{ ...me, isCurrentUser: true }, { ...lockjaw, isOwner: true }, snowman]
          : [{ ...me, isCurrentUser: true }, mira],
        messages: group ? api.messages : [],
        hasMore: false,
        readCursors: { 1: 12, 2: 15, 3: 13 },
        isArchived: false,
        isPinned: group && api.pinned,
        isMuted: false,
        isOwner: false,
        blockedEither: false,
        blockedByMe: false,
        accountDeleted: false,
        previousReadMessageId: 12,
        capabilities: { reactionSet: ["👍", "🔥", "💀"] },
      });
    }
    return json(route, { error: `Unmocked ${path}` }, 404);
  });
  return api;
}

async function logIn(page: Page) {
  await page.goto("/");
  await page.getByLabel("Username or email").fill("NuKleZ");
  await page.getByLabel("Password", { exact: true }).fill("wrong");
  await page.getByRole("button", { name: "Log in" }).click();
  await expect(page.getByRole("alert")).toContainText("Invalid credentials");
  await page.getByLabel("Password", { exact: true }).fill("test-password");
  await page.getByRole("button", { name: "Log in" }).click();
  await page.getByLabel("Verification code").fill("012345");
  await page.getByRole("button", { name: "Verify" }).click();
  await expect(page.getByRole("complementary", { name: "Conversations" })).toBeVisible();
}

// Waits out the menus' short fade-in before capturing.
const shot = async (page: Page, name: string) => {
  if (!process.env.SCREENSHOT_DIR) return;
  await page.waitForTimeout(150);
  await page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/${name}.png` });
};

test.use({ viewport: { width: 1440, height: 900 } });

test("log in with two-factor, read and reply in a conversation", async ({ page }) => {
  const api = await mockApi(page);
  await page.goto("/");
  await shot(page, "01-login");
  await logIn(page);

  const list = page.getByRole("complementary", { name: "Conversations" });
  const row = list.getByRole("button", { name: /ANZ Open/ });
  await expect(row).toContainText("lockjaw: Server is live");
  await expect(row).toContainText("3");
  await expect(page.getByRole("button", { name: "Messages", exact: true })).toContainText("3");
  await expect(page.getByText("Select a conversation")).toBeVisible();

  await row.click();
  const thread = page.getByRole("region", { name: "Conversation", exact: true });
  await expect(thread.getByText("lockjaw created the group")).toBeVisible();
  await expect(thread.getByText("New messages")).toBeVisible();
  // Message text is never parsed as markup.
  await expect(thread.getByText("<img src=x onerror=alert(1)>")).toBeVisible();
  await expect(thread.locator(".mention")).toHaveText("@NuKleZ");
  const details = page.getByRole("complementary", { name: "Conversation details" });
  await expect(details).toContainText("3 members");
  // An account's own picture is fetched and shown; the rest use the site default.
  await expect(details.locator(".member", { hasText: "lockjaw" }).locator("img")).toHaveAttribute("src", /^blob:/);
  await expect(details.locator(".member", { hasText: "sn0wman" }).locator("img")).toHaveAttribute("src", /default-avatar/);
  await shot(page, "02-thread");

  await thread.getByText("Bracket is up").hover();
  await thread.getByRole("button", { name: "React 👍" }).first().click();
  await expect(thread.locator(".reaction.is-mine")).toContainText("1");

  await thread.getByLabel("Message", { exact: true }).fill("On my way");
  await thread.getByLabel("Message", { exact: true }).press("Enter");
  await expect(thread.locator(".message__text").last()).toHaveText("On my way");
  await expect(thread.getByText("Seen by 1 of 2")).toBeVisible();
  await expect(row).toContainText("You: On my way");

  await thread.getByRole("button", { name: "More conversation actions" }).click();
  await page.getByRole("menuitem", { name: "Pin" }).click();
  await expect(list.getByText("Pinned")).toBeVisible();
  expect(api.calls).toContain("POST /messages/conversations/group-1/pin");

  await list.getByLabel("Search conversations").fill("absent");
  await expect(list.getByText("No matches")).toBeVisible();
});

test("friends, a new message, notifications and signing out", async ({ page }) => {
  const api = await mockApi(page);
  await logIn(page);

  await page.getByRole("button", { name: /Friends/ }).click();
  const friends = page.getByRole("region", { name: "Friends" });
  await expect(friends.getByText("Online — 2")).toBeVisible();
  await expect(friends.getByText("mira")).toBeHidden();
  await shot(page, "03-friends");
  await friends.getByRole("tab", { name: /Pending/ }).click();
  await friends.getByRole("button", { name: "Accept" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Friend added" })).toBeVisible();

  await page.getByRole("button", { name: "New message" }).click();
  const compose = page.getByRole("region", { name: "New message" });
  await expect(compose.getByRole("button", { name: /lockjaw/ })).toBeVisible();
  await compose.getByLabel("To").fill("pra");
  await compose.getByRole("button", { name: /praxis/ }).click();
  await compose.getByLabel("First message").fill("Scrim Wednesday?");
  await shot(page, "04-compose");
  await compose.getByRole("button", { name: "Send" }).click();
  await expect(page.getByRole("region", { name: "Conversation", exact: true })).toContainText("praxis");

  await page.getByRole("button", { name: "Notifications" }).click();
  await expect(page.getByRole("dialog", { name: "Notifications" })).toContainText("Quarterfinal scheduled");
  await shot(page, "05-notifications");
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "Message settings" }).click();
  await page.getByRole("switch", { name: /Message sounds/ }).uncheck({ force: true });
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("button", { name: "Turn message sounds on" })).toBeVisible();

  await page.getByRole("button", { name: "Account menu" }).click();
  await page.getByRole("button", { name: "Sign Out" }).click();
  await expect(page.getByRole("heading", { name: "Log in" })).toBeVisible();
  expect(api.calls).toContain("POST /auth/logout");
});

test("right-click menus in the inbox, a conversation and the message box", async ({ page }) => {
  const api = await mockApi(page);
  await logIn(page);
  const list = page.getByRole("complementary", { name: "Conversations" });
  const row = list.getByRole("button", { name: /ANZ Open/ });
  const menu = page.getByRole("menu");

  await row.click({ button: "right" });
  await expect(menu.getByRole("menuitem", { name: "Mark as read" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Leave conversation" })).toBeVisible();
  // Drawn with the app's popover surface, border and type, not the WebView's menu.
  await expect(menu).toHaveCSS("background-color", "rgb(20, 20, 21)");
  await expect(menu).toHaveCSS("border-top-color", "rgb(46, 46, 49)");
  await expect(menu.getByRole("menuitem", { name: "Leave conversation" })).toHaveCSS("color", "rgb(255, 138, 158)");
  await menu.getByRole("menuitem", { name: "Pin" }).hover();
  await shot(page, "10-menu-conversation");
  await menu.getByRole("menuitem", { name: "Mark as read" }).click();
  await expect(menu).toBeHidden();
  expect(api.calls).toContain("POST /messages/conversations/group-1/mark-read");
  // Only as far as the message the row showed: one that arrived since stays unread.
  expect(api.readBody).toEqual({ up_to_message_id: api.messages.at(-1)?.id });
  await expect(row.locator(".count")).toHaveCount(0);

  await row.click();
  const thread = page.getByRole("region", { name: "Conversation", exact: true });
  await thread.getByText("Bracket is up").click({ button: "right" });
  await expect(menu.getByRole("menuitem", { name: "React 👍" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Reply" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: /^Copy/ })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "View profile" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Delete message" })).toHaveCount(0);
  await menu.getByRole("menuitem", { name: "Reply" }).hover();
  await shot(page, "11-menu-message");
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();

  // The hover toolbar's More button opens the same menu; your own messages can be edited and deleted.
  await thread.getByText("<img src=x onerror=alert(1)>").hover();
  await thread.locator(".message", { hasText: "<img src=x" }).getByRole("button", { name: "More" }).click();
  await expect(menu.getByRole("menuitem", { name: "Edit message" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Delete message" })).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await expect(menu.getByRole("menuitem").first()).toBeFocused();
  await menu.getByRole("menuitem", { name: "Reply" }).click();
  await expect(thread.getByText("Replying to")).toBeVisible();

  const box = thread.getByLabel("Message", { exact: true });
  await box.fill("hello");
  await box.click({ button: "right" });
  await expect(menu.getByRole("menuitem", { name: /^Paste/ })).toBeEnabled();
  await expect(menu.getByRole("menuitem", { name: /^Select all/ })).toBeEnabled();
  await expect(menu.getByRole("menuitem", { name: /^Cut/ })).toBeDisabled();
  await shot(page, "12-menu-text");
  await menu.getByRole("menuitem", { name: /^Select all/ }).click();
  expect(await box.evaluate((field: HTMLTextAreaElement) => field.selectionEnd - field.selectionStart)).toBe(5);

  // Anywhere else the WebView's own menu (Back, Reload, Inspect) does not open.
  const prevented = await thread.locator(".thread__head").evaluate((element) =>
    !element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 700, clientY: 100 })));
  expect(prevented).toBe(true);
  await expect(menu).toBeHidden();
});

test("photos attach, preview, upload, send and open", async ({ page }) => {
  const api = await mockApi(page);
  await logIn(page);
  await page.getByRole("complementary", { name: "Conversations" }).getByRole("button", { name: /ANZ Open/ }).click();
  const thread = page.getByRole("region", { name: "Conversation", exact: true });
  const box = thread.getByLabel("Message", { exact: true });
  const picker = thread.locator('input[type="file"]');
  const strip = thread.getByRole("list", { name: "Photos to send" });
  const toastText = (text: string) => page.getByRole("status").filter({ hasText: text });
  const lineup = readFileSync("src-tauri/icons/128x128@2x.png");
  const bracket = readFileSync("src-tauri/icons/Square310x310Logo.png");

  await expect(thread.getByRole("button", { name: "Attach photos" })).toBeVisible();
  await picker.setInputFiles([
    { name: "lineup.png", mimeType: "image/png", buffer: lineup },
    { name: "bracket.png", mimeType: "image/png", buffer: bracket },
    { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") },
  ]);
  await expect(toastText("Only photos can be attached")).toBeVisible();
  await expect(strip.getByRole("listitem")).toHaveCount(2);
  await box.fill("Lineup and bracket for tonight");
  await shot(page, "13-attach");

  await strip.getByRole("button", { name: "Remove bracket.png" }).click();
  await expect(strip.getByRole("listitem")).toHaveCount(1);
  await picker.setInputFiles({ name: "huge.png", mimeType: "image/png", buffer: Buffer.alloc(10 * 1024 * 1024 + 1) });
  await expect(toastText("That photo is too large")).toBeVisible();
  await expect(strip.getByRole("listitem")).toHaveCount(1);

  // Dragging files over the conversation shows where to drop them.
  const files = await page.evaluateHandle(() => {
    const transfer = new DataTransfer();
    transfer.items.add(new File(["x"], "dropped.png", { type: "image/png" }));
    return transfer;
  });
  await thread.locator(".thread__column").dispatchEvent("dragover", { dataTransfer: files });
  await expect(thread.getByText("Drop photos to send")).toBeVisible();
  await shot(page, "14-drop");
  await thread.locator(".thread__column").dispatchEvent("drop", { dataTransfer: files });
  await expect(thread.getByText("Drop photos to send")).toBeHidden();
  await expect(strip.getByRole("listitem")).toHaveCount(2);
  await strip.getByRole("button", { name: "Remove dropped.png" }).click();

  await box.press("Enter");
  await expect(strip).toBeHidden();
  await expect.poll(() => api.sent.length).toBe(1);
  expect(api.uploads).toHaveLength(1);
  expect(api.uploads[0].contentType).toMatch(/^multipart\/form-data; boundary=/);
  expect(api.sent[0]).toMatchObject({
    message: "Lineup and bracket for tonight",
    mediaUrls: ["https://invid.au/mobile/messages/media/2026/12/07/up-0.png?sig=1"],
  });
  const sentPhoto = thread.locator(".message").last().locator("img.photo");
  await expect(sentPhoto).toBeVisible();

  await sentPhoto.click();
  const viewer = page.getByRole("dialog", { name: "Photo" });
  await expect(viewer).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(viewer).toBeHidden();

  await sentPhoto.click({ button: "right" });
  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitem", { name: "Open photo" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Copy photo" })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Save photo" })).toBeVisible();
  await menu.getByRole("menuitem", { name: "Open photo" }).hover();
  await shot(page, "15-menu-photo");
  await page.keyboard.press("Escape");

  // A message can be photos alone.
  await picker.setInputFiles({ name: "map.png", mimeType: "image/png", buffer: bracket });
  await box.press("Enter");
  await expect.poll(() => api.sent.length).toBe(2);
  expect(api.sent[1]).toMatchObject({ message: "", mediaUrls: ["https://invid.au/mobile/messages/media/2026/12/07/up-0.png?sig=1"] });
});

test.describe("tray menu on Windows", () => {
  test.use({ userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130 Safari/537.36" });

  test("is themed like the app and changes the shared settings", async ({ browser }) => {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const app = await context.newPage();
    await mockApi(app);
    await logIn(app);

    const tray = await context.newPage();
    await tray.addInitScript(() => {
      const view = window as unknown as Record<string, unknown>;
      const calls: unknown[] = [];
      let startup = false;
      view.trayCalls = calls;
      view.isTauri = true;
      view.__TAURI_INTERNALS__ = {
        metadata: { currentWindow: { label: "tray-menu" }, currentWebview: { label: "tray-menu", windowLabel: "tray-menu" } },
        transformCallback: () => 0,
        unregisterCallback: () => undefined,
        async invoke(command: string, args: Record<string, unknown>) {
          calls.push([command, args]);
          if (command === "plugin:autostart|is_enabled") return startup;
          if (command === "plugin:autostart|enable") startup = true;
          if (command === "plugin:autostart|disable") startup = false;
          return null;
        },
      };
    });
    await tray.setViewportSize({ width: 300, height: 340 });
    await tray.goto("/tray-menu.html");
    const menu = tray.getByRole("menu", { name: "Invid Desktop" });
    await expect(menu.getByRole("menuitem", { name: "Open Invid Desktop" })).toBeVisible();
    await expect(menu.getByRole("menuitem", { name: "Check for updates…" })).toBeVisible();
    const startup = menu.getByRole("menuitemcheckbox", { name: "Start with Windows" });
    await expect(startup).toHaveAttribute("aria-checked", "false");
    await expect(tray.locator("body")).toHaveCSS("background-color", "rgb(20, 20, 21)");
    await expect(menu.getByRole("menuitem", { name: "Quit Invid Desktop" })).toHaveCSS("color", "rgb(255, 138, 158)");

    const mute = menu.getByRole("menuitemcheckbox", { name: "Mute notifications" });
    await expect(mute).toHaveAttribute("aria-checked", "false");
    await mute.click();
    await expect(mute).toHaveAttribute("aria-checked", "true");
    await startup.click();
    await expect(startup).toHaveAttribute("aria-checked", "true");
    await menu.getByRole("menuitem", { name: "Check for updates…" }).hover();
    await menu.screenshot(process.env.SCREENSHOT_DIR ? { path: `${process.env.SCREENSHOT_DIR}/16-tray-menu.png` } : {});

    await menu.getByRole("menuitem", { name: "Check for updates…" }).click();
    const calls = await tray.evaluate(() => (window as unknown as { trayCalls: [string, Record<string, unknown>][] }).trayCalls);
    expect(calls).toContainEqual(["tray_menu", { action: "updates" }]);
    expect(calls).toContainEqual(["plugin:autostart|enable", expect.anything()]);
    expect(calls.some(([command, args]) => command === "plugin:window|set_size" && JSON.stringify(args).includes("248"))).toBe(true);

    // The main window picks up the tray's change.
    await app.getByRole("button", { name: "Message settings" }).click();
    await expect(app.getByRole("switch", { name: /Mute all notifications/ })).toBeChecked();
    await context.close();
  });
});

test("menu text sits left beside its icon, and the details panel stays as it was left", async ({ page }) => {
  await mockApi(page);
  await logIn(page);
  // The icon keeps its own width; the label starts right after it.
  const leftAligned = async (item: ReturnType<Page["getByRole"]>) => {
    const icon = await item.locator(".icon").boundingBox();
    const box = await item.boundingBox();
    expect(icon!.width).toBeLessThan(24);
    expect(icon!.x - box!.x).toBeLessThan(16);
  };

  await page.getByRole("button", { name: "Account menu" }).click();
  await leftAligned(page.getByRole("button", { name: "Sign Out" }));
  await shot(page, "17-account-menu");
  await page.keyboard.press("Escape");

  await page.getByRole("complementary", { name: "Conversations" }).getByRole("button", { name: /ANZ Open/ }).click();
  const thread = page.getByRole("region", { name: "Conversation", exact: true });
  await thread.getByRole("button", { name: "More conversation actions" }).click();
  await leftAligned(page.getByRole("menuitem", { name: "Pin" }));
  await leftAligned(page.getByRole("menuitem", { name: "Leave conversation" }));
  await shot(page, "18-conversation-menu");
  await page.keyboard.press("Escape");

  const details = page.getByRole("complementary", { name: "Conversation details" });
  await expect(details).toBeVisible();
  await thread.getByRole("button", { name: "Conversation details" }).click();
  await expect(details).toBeHidden();

  // Closed stays closed after the app restarts.
  await page.evaluate(() => localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: { id: 1, username: "NuKleZ" } })));
  await page.reload();
  await page.getByRole("complementary", { name: "Conversations" }).getByRole("button", { name: /ANZ Open/ }).click();
  await expect(thread.getByText("Bracket is up")).toBeVisible();
  await expect(details).toBeHidden();

  // And open stays open.
  await thread.getByRole("button", { name: "Conversation details" }).click();
  await expect(details).toBeVisible();
  await page.reload();
  await page.getByRole("complementary", { name: "Conversations" }).getByRole("button", { name: /ANZ Open/ }).click();
  await expect(details).toBeVisible();
});

test("presence follows the person: active while they use the computer, not once they stop", async ({ page }) => {
  const beats: unknown[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/mobile/presence/heartbeat")) beats.push(request.postDataJSON());
  });
  await page.clock.install();
  await mockApi(page);
  await logIn(page);
  await expect.poll(() => beats).toEqual([{ active: true }]);

  // Nothing is touched for two and a half minutes: the app stays online, no
  // longer active.
  await page.clock.runFor("02:30");
  await expect.poll(() => beats.at(-1)).toEqual({ active: false });

  // Coming back is reported within seconds, well before the next minute's beat.
  const before = beats.length;
  await page.mouse.move(200, 200);
  await page.clock.runFor(6_000);
  await expect.poll(() => beats.length).toBe(before + 1);
  expect(beats.at(-1)).toEqual({ active: true });
});

test("a remembered session resumes without the log-in form", async ({ page }) => {
  await mockApi(page);
  await page.addInitScript(() => {
    localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: { id: 1, username: "NuKleZ" } }));
  });
  await page.goto("/");
  await expect(page.getByRole("complementary", { name: "Conversations" })).toBeVisible();
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("invid.session")!).refreshToken)).toBe("refresh-2");
});

test.describe("start-up update on Windows", () => {
  test.use({ userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130 Safari/537.36" });

  // Stands in for the Tauri runtime: the first update check fails, the second
  // finds 0.2.2 and streams a 4 MB download that pauses half way.
  const fakeTauri = (page: Page) => page.addInitScript(() => {
    const callbacks = new Map<number, (message: unknown) => void>();
    let nextId = 1;
    let checks = 0;
    const view = window as unknown as Record<string, unknown>;
    view.isTauri = true;
    view.__TAURI_INTERNALS__ = {
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
      transformCallback(callback: (message: unknown) => void) {
        callbacks.set(nextId, callback);
        return nextId++;
      },
      unregisterCallback: (id: number) => callbacks.delete(id),
      async invoke(command: string, args: { onEvent?: { id: number } }) {
        if (command === "plugin:updater|check") {
          if (checks++ === 0) throw new Error("offline");
          return { rid: 1, currentVersion: "0.2.1", version: "0.2.2", rawJson: {} };
        }
        if (command === "plugin:updater|download_and_install") {
          const send = callbacks.get(args.onEvent!.id)!;
          const half = 2 * 1_048_576;
          send({ index: 0, message: { event: "Started", data: { contentLength: 2 * half } } });
          send({ index: 1, message: { event: "Progress", data: { chunkLength: half } } });
          await new Promise<void>((resume) => { view.finishDownload = resume; });
          send({ index: 2, message: { event: "Progress", data: { chunkLength: half } } });
          send({ index: 3, message: { event: "Finished" } });
          return new Promise(() => undefined); // the installer takes over from here
        }
        return null;
      },
    };
  });

  test("a failed check can be retried, then downloads and installs", async ({ page }) => {
    await fakeTauri(page);
    await page.goto("/");
    await expect(page.getByRole("status")).toContainText("Couldn’t check for updates");
    await shot(page, "07-update-error");

    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("status")).toContainText("Downloading update");
    await expect(page.getByRole("status")).toContainText("2.0 of 4.0 MB");
    await expect(page.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");
    await shot(page, "08-update-download");

    await page.evaluate(() => (window as unknown as { finishDownload: () => void }).finishDownload());
    await expect(page.getByRole("status")).toContainText("Installing update");
    await expect(page.getByRole("status")).toContainText("v0.2.1 → v0.2.2");
    await shot(page, "09-update-install");
  });

  test("a failed check can be skipped", async ({ page }) => {
    await fakeTauri(page);
    await page.goto("/");
    await page.getByRole("button", { name: "Continue without updating" }).click();
    await expect(page.getByRole("heading", { name: "Log in" })).toBeVisible();
  });
});
