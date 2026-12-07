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
}

async function mockApi(page: Page): Promise<Api> {
  const api: Api = {
    calls: [],
    pinned: false,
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

  // A 1x1 PNG standing in for a profile picture on the site.
  await page.route("**/uploads/avatars/**", (route) => route.fulfill({
    contentType: "image/png",
    body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==", "base64"),
  }));

  await page.route("**/mobile/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname.replace("/mobile", "");
    const body = request.postDataJSON?.() ?? {};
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
            unreadCount: 3,
            hasMention: true,
            lastMessage: last.message,
            lastSenderId: last.senderId,
            lastSenderUsername: last.senderUsername,
          }),
          conversation("direct-2", "mira", [mira], { presence: "offline", lastMessage: "GG! Rematch next week?", lastSenderId: 4, lastMessageAt: minutesAgo(180), isMuted: true }),
        ],
        hasMore: false,
      });
    }
    if (path === "/messages/send") {
      expect(body).toMatchObject({ conversationId: "group-1", message: "On my way" });
      const saved = { id: 15, message: body.message, senderId: 1, senderUsername: "NuKleZ", createdAt: new Date().toISOString(), clientMsgId: body.clientMsgId, type: "user", reactions: {} };
      api.messages.push(saved);
      return json(route, saved, 201);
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

const shot = (page: Page, name: string) =>
  process.env.SCREENSHOT_DIR ? page.screenshot({ path: `${process.env.SCREENSHOT_DIR}/${name}.png` }) : Promise.resolve();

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

test("a remembered session resumes without the log-in form", async ({ page }) => {
  await mockApi(page);
  await page.addInitScript(() => {
    localStorage.setItem("invid.session", JSON.stringify({ refreshToken: "refresh", user: { id: 1, username: "NuKleZ" } }));
  });
  await page.goto("/");
  await expect(page.getByRole("complementary", { name: "Conversations" })).toBeVisible();
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("invid.session")!).refreshToken)).toBe("refresh-2");
});
