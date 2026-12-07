import { expect, test } from "@playwright/test";

const auth = { accessToken: "access", refreshToken: "refresh", user: { id: 1, username: "player" } };
const thread = {
  conversationId: "thread-1",
  conversationName: "Teammate",
  lastMessage: "Ready for tonight?",
  lastMessageAt: "2026-11-02T08:30:00Z",
  unreadCount: 2,
};
const olderThread = { ...thread, conversationId: "thread-2", conversationName: "Practice squad", unreadCount: 0 };
const message = {
  id: 20,
  message: "<img src=x onerror=alert(1)>",
  senderId: 2,
  senderUsername: "Teammate",
  createdAt: "2026-11-02T08:30:00Z",
  type: "user",
};

test("sign-in, two-factor and the desktop inbox", async ({ page }) => {
  let attempts = 0;
  await page.route("**/mobile/auth/login", async (route) => {
    expect(route.request().postDataJSON()).toEqual({ username: "player", password: "test-password" });
    attempts += 1;
    if (attempts === 1) return route.fulfill({ status: 401, json: { error: "Invalid credentials" } });
    await expect(page.getByRole("status").filter({ hasText: "Logging in" })).toBeVisible();
    return route.fulfill({ json: { status: "TWOFA_REQUIRED", ticket: "ticket", method: "email" } });
  });
  await page.route("**/mobile/auth/verify-2fa", async (route) => {
    expect(route.request().postDataJSON()).toEqual({ ticket: "ticket", code: "012345" });
    return route.fulfill({ json: auth });
  });
  await page.route("**/mobile/messages/conversations?*", async (route) => {
    const query = new URL(route.request().url()).searchParams;
    expect(route.request().headers().authorization).toBe("Bearer access");
    const found = query.get("q") === "absent" ? [] : query.get("page") === "2" ? [olderThread] : [thread];
    return route.fulfill({
      json: { conversations: found, hasMore: found[0] === thread },
    });
  });
  await page.route("**/mobile/messages/conversations/thread-1?*", async (route) => {
    const query = new URL(route.request().url()).searchParams;
    const earlier = query.get("beforeMessageId");
    if (earlier) {
      expect(earlier).toBe("20");
      expect(query.get("markRead")).toBe("false");
    }
    return route.fulfill({
      json: {
        conversationName: thread.conversationName,
        messages: earlier ? [{ ...message, id: 19, message: "Earlier message" }] : [message],
        hasMore: !earlier,
      },
    });
  });
  await page.route("**/mobile/auth/logout", async (route) => {
    expect(route.request().postDataJSON()).toEqual({ refreshToken: "refresh" });
    return route.fulfill({ status: 204 });
  });

  await page.goto("/");
  await page.getByLabel("Username or email").fill("player");
  await page.getByLabel("Password").fill("test-password");
  await page.getByRole("button", { name: "Log in" }).click();
  await expect(page.getByRole("alert")).toHaveText("Invalid credentials");
  await page.getByRole("button", { name: "Log in" }).click();
  await expect(page.getByText("Enter the six-digit code sent to your email.")).toBeVisible();
  await page.getByLabel("Verification code").fill("012345");
  await page.getByRole("button", { name: "Verify code" }).click();

  await expect(page.getByRole("heading", { name: "Messages", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Load more", exact: true }).click();
  await expect(page.getByRole("button", { name: /Practice squad/ })).toBeVisible();

  const conversation = page.getByRole("button", { name: /Teammate/ });
  await expect(conversation.getByLabel("2 unread")).toBeVisible();
  await conversation.click();
  await expect(conversation.getByLabel("2 unread")).toBeHidden();
  await expect(page.getByText(message.message, { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Load earlier messages" }).click();
  await expect(page.getByText("Earlier message")).toBeVisible();

  await page.setViewportSize({ width: 520, height: 660 });
  await page.getByRole("button", { name: "Back to messages" }).click();
  await expect(conversation).toBeFocused();
  await page.getByRole("searchbox").fill("absent");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect(page.getByText("No results")).toBeVisible();
  await page.getByRole("button", { name: "Home", exact: true }).click();
  await expect(page.getByRole("button", { name: "Open inbox" })).toBeVisible();
  await page.getByRole("button", { name: "Open inbox" }).click();
  await expect(page.getByRole("button", { name: /Teammate/ })).toBeVisible();
  await page.getByRole("button", { name: "Log out" }).click();
  await expect(page.getByRole("heading", { name: "Log in" })).toBeVisible();
});

test("inbox and thread requests share a refresh and recover from list errors", async ({ page }) => {
  let expired = false;
  let refreshes = 0;
  let nextListFails = true;
  await page.route("**/mobile/auth/login", (route) => route.fulfill({ json: auth }));
  await page.route("**/mobile/auth/refresh", async (route) => {
    refreshes += 1;
    expect(route.request().postDataJSON()).toEqual({ refreshToken: "refresh" });
    return route.fulfill({ json: { accessToken: "new-access", refreshToken: "new-refresh" } });
  });
  await page.route("**/mobile/messages/conversations?*", async (route) => {
    if (nextListFails) {
      nextListFails = false;
      return route.fulfill({ status: 503, json: { error: "Temporarily unavailable" } });
    }
    if (expired && route.request().headers().authorization === "Bearer access") {
      return route.fulfill({ status: 401, json: { error: "Unauthorized" } });
    }
    return route.fulfill({ json: { conversations: [thread], hasMore: false } });
  });
  await page.route("**/mobile/messages/conversations/thread-1?*", async (route) => {
    if (expired && route.request().headers().authorization === "Bearer access") {
      return route.fulfill({ status: 401, json: { error: "Unauthorized" } });
    }
    return route.fulfill({
      json: { conversationName: "Teammate", messages: [{ ...message, message: expired ? "Refreshed" : "Original" }] },
    });
  });

  await page.goto("/");
  await page.getByLabel("Username or email").fill("player");
  await page.getByLabel("Password").fill("test-password");
  await page.getByRole("button", { name: "Log in" }).click();
  await expect(page.getByText("Temporarily unavailable")).toBeVisible();
  await page.getByRole("button", { name: "Try again" }).click();
  await page.getByRole("button", { name: /Teammate/ }).click();
  await expect(page.getByText("Original")).toBeVisible();
  expired = true;
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByText("Refreshed")).toBeVisible();
  await expect(page.getByRole("button", { name: /Teammate/ })).toBeVisible();
  expect(refreshes).toBe(1);
});

test("the Windows app opens when the update feed is unavailable", async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "userAgent", { value: "Windows test WebView" });
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command !== "plugin:updater|check") throw new Error(`Unexpected command: ${command}`);
          await new Promise<void>((resolve) => {
            window.addEventListener("fail-update-check", () => resolve(), { once: true });
          });
          throw new Error("No connection to the update feed");
        },
      },
    });
  });

  await page.goto("/");
  await expect(page.getByRole("status")).toHaveText("Checking for updates…");
  await page.evaluate(() => window.dispatchEvent(new Event("fail-update-check")));
  await expect(page.getByRole("heading", { name: "Log in" })).toBeVisible();
});
