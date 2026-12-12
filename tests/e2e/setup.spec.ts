import { expect, test, type Page } from "@playwright/test";

// Invid.au Setup in a browser, with the native side stubbed where the app
// reaches it: window.__TAURI_INTERNALS__.invoke. Each test controls what the
// commands answer through window.__setup.

const SETUP = "http://localhost:4174/";
const MB = 1_048_576;
const DEFAULT_DIR = "C:\\Users\\Player\\AppData\\Local\\Invid Desktop";
const shots = process.env.SCREENSHOT_DIR;

interface Stub {
  existing?: { version: string; dir: string; relation: "older" | "same" | "newer" } | null;
  checkDir?: { ok: true } | { ok: false; message: string };
  browseTo?: string | null;
}

async function openSetup(page: Page, stub: Stub = {}) {
  await page.setViewportSize({ width: 640, height: 700 });
  await page.addInitScript((options: Stub) => {
    const state = {
      calls: [] as { cmd: string; args: Record<string, unknown> }[],
      progress: { percent: 0, file: null as string | null },
      finish: null as null | ((result: unknown) => void),
      fail: null as null | ((error: unknown) => void),
      launched: false,
      quit: false,
    };
    const answers: Record<string, (args: Record<string, unknown>) => unknown> = {
      setup_info: () => ({
        version: "0.2.3",
        payloadBytes: 5_662_310,
        installedBytes: 15_938_355,
        defaultDir: "C:\\Users\\Player\\AppData\\Local\\Invid Desktop",
        existing: options.existing ?? null,
      }),
      check_dir: () => options.checkDir ?? { ok: true },
      browse: () => options.browseTo ?? null,
      install: () => new Promise((resolve, reject) => {
        state.finish = resolve;
        state.fail = reject;
      }),
      install_progress: () => state.progress,
      launch_app: () => { state.launched = true; },
      open_terms: () => undefined,
      quit: () => { state.quit = true; },
    };
    Object.assign(window, {
      __setup: state,
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
        transformCallback: () => 0,
        invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
          state.calls.push({ cmd, args });
          if (cmd.startsWith("plugin:window|")) return null;
          const answer = answers[cmd];
          if (!answer) throw new Error(`Unexpected command ${cmd}`);
          return answer(args);
        },
      },
    });
  }, stub);
  await page.goto(SETUP);
  await expect(page.getByText("Invid Desktop for Windows · v0.2.3 · 5.4 MB")).toBeVisible();
}

const calls = (page: Page, cmd: string) =>
  page.evaluate((name) => (window as any).__setup.calls.filter((call: { cmd: string }) => call.cmd === name), cmd);

async function shot(page: Page, name: string) {
  if (!shots) return;
  await page.waitForTimeout(200); // let the progress bar's width transition settle
  await page.screenshot({ path: `${shots}/${name}.png` });
}

test("options show the real default folder, size and choices", async ({ page }) => {
  await openSetup(page);
  await expect(page.getByRole("heading", { name: "Install Invid Desktop" })).toBeVisible();
  await expect(page.getByLabel("Install location")).toHaveValue(DEFAULT_DIR);
  await expect(page.getByText(`Needs ${Math.ceil(15_938_355 / MB)} MB of free space.`)).toBeVisible();
  await expect(page.getByLabel("Open Invid Desktop when I sign in to my computer")).toBeChecked();
  await expect(page.getByLabel("Create a desktop shortcut")).toBeChecked();
  await expect(page.getByRole("listitem").filter({ hasText: "Options" })).toHaveAttribute("aria-current", "step");
  await shot(page, "01-options");

  await page.getByRole("button", { name: "Terms of Service" }).click();
  expect(await calls(page, "open_terms")).toHaveLength(1);
});

test("browse picks a folder and setup checks it", async ({ page }) => {
  await openSetup(page, { browseTo: "D:\\Games\\Invid Desktop" });
  await page.getByRole("button", { name: "Browse" }).click();
  await expect(page.getByLabel("Install location")).toHaveValue("D:\\Games\\Invid Desktop");
  await expect.poll(async () => (await calls(page, "check_dir")).map((call: { args: { dir: string } }) => call.args.dir))
    .toContain("D:\\Games\\Invid Desktop");
});

test("a folder without space or access shows an inline error", async ({ page }) => {
  const message = "Not enough free space: Invid.au needs 16 MB and the drive has 3 MB free.";
  await openSetup(page, { checkDir: { ok: false, message } });
  await expect(page.getByRole("alert")).toHaveText(message);
  await expect(page.getByLabel("Install location")).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByRole("button", { name: "Install" })).toBeDisabled();
  await shot(page, "07-not-enough-space");
});

test("installing reports progress, then finishes with the chosen options", async ({ page }) => {
  await openSetup(page);
  await page.getByText("Create a desktop shortcut").click();
  await expect(page.getByLabel("Create a desktop shortcut")).not.toBeChecked();
  await page.getByRole("button", { name: "Install" }).dblclick();

  const bar = page.getByRole("progressbar", { name: "Installing Invid Desktop" });
  await expect(bar).toHaveAttribute("aria-valuenow", "0");
  await expect(page.getByText("Preparing…")).toBeVisible();
  await expect(page.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await expect(page.getByRole("navigation", { name: "Setup" }).getByRole("button", { name: "Close" })).toBeDisabled();
  const installs = await calls(page, "install");
  expect(installs).toHaveLength(1);
  expect(installs[0].args).toEqual({ options: { dir: DEFAULT_DIR, startup: true, shortcut: false } });

  await page.evaluate(() => { (window as any).__setup.progress = { percent: 40, file: "invid-desktop-app.exe" }; });
  await expect(bar).toHaveAttribute("aria-valuenow", "40");
  await expect(page.getByText("40%")).toBeVisible();
  await expect(page.getByText("invid-desktop-app.exe")).toBeVisible();
  await shot(page, "02-installing-40");

  // A progress report of 100 still waits for the installer's own result.
  await page.evaluate(() => { (window as any).__setup.progress = { percent: 100, file: "uninstall.exe" }; });
  await expect(bar).toHaveAttribute("aria-valuenow", "99");

  await page.evaluate(() => (window as any).__setup.finish({ warning: null }));
  await expect(page.getByRole("heading", { name: "Setup complete" })).toBeVisible();
  await expect(page.getByText("Invid Desktop is installed")).toBeVisible();
  await expect(page.getByText("Updates install automatically when the app starts.", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Launch Invid Desktop" })).toBeFocused();
  await shot(page, "04-done-without-shortcut");

  await page.getByRole("button", { name: "Launch Invid Desktop" }).click();
  await expect.poll(() => page.evaluate(() => (window as any).__setup.quit)).toBe(true);
  expect(await page.evaluate(() => (window as any).__setup.launched)).toBe(true);
});

test("done mentions the desktop shortcut when it was made", async ({ page }) => {
  await openSetup(page);
  await page.getByRole("button", { name: "Install" }).click();
  await page.evaluate(() => (window as any).__setup.finish({ warning: null }));
  await expect(page.getByText("A shortcut is on your desktop. Updates install automatically when the app starts.")).toBeVisible();
  await shot(page, "03-done-with-shortcut");
  await page.locator(".setup__foot").getByRole("button", { name: "Close" }).click();
  expect(await page.evaluate(() => (window as any).__setup.quit)).toBe(true);
});

test("a failed install shows the error and never says installed", async ({ page }) => {
  await openSetup(page);
  await page.getByRole("button", { name: "Install" }).click();
  await page.evaluate(() => { (window as any).__setup.progress = { percent: 63, file: "invid-desktop-app.exe" }; });
  await page.evaluate(() => (window as any).__setup.fail("The installer stopped before finishing (exit code 2)."));
  await expect(page.getByRole("alert")).toContainText("Setup couldn't finish");
  await expect(page.getByText("The installer stopped before finishing (exit code 2).")).toBeVisible();
  await expect(page.getByText("Invid Desktop is installed")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Start again" })).toBeFocused();
  await shot(page, "06-error");

  await page.getByRole("button", { name: "Start again" }).click();
  await expect(page.getByRole("button", { name: "Install" })).toBeVisible();
});

test("cancel closes setup without installing", async ({ page }) => {
  await openSetup(page);
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText("Setup closed")).toBeVisible();
  await expect(page.getByText("Nothing was installed.")).toBeVisible();
  expect(await calls(page, "install")).toHaveLength(0);
  await shot(page, "05-cancelled");
  await page.getByRole("button", { name: "Start again" }).click();
  await expect(page.getByRole("heading", { name: "Install Invid Desktop" })).toBeVisible();
});

test("an existing install is updated in place", async ({ page }) => {
  const dir = "D:\\Apps\\Invid Desktop";
  await openSetup(page, { existing: { version: "0.2.2", dir, relation: "older" } });
  await expect(page.getByRole("note")).toContainText("Invid Desktop v0.2.2 is installed.");
  await expect(page.getByRole("note")).toContainText("If Invid Desktop is open, setup closes it first.");
  await expect(page.getByLabel("Install location")).toHaveValue(dir);
  await expect(page.getByRole("button", { name: "Browse" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Update" })).toBeVisible();
  await shot(page, "08-already-installed-older");
});

test("the same version offers a reinstall", async ({ page }) => {
  await openSetup(page, { existing: { version: "0.2.3", dir: DEFAULT_DIR, relation: "same" } });
  await expect(page.getByRole("note")).toContainText("This version of Invid Desktop is already installed.");
  await expect(page.getByRole("button", { name: "Reinstall" })).toBeVisible();
  await shot(page, "09-already-installed-same");
});

test("setup is keyboard usable", async ({ page }) => {
  await openSetup(page);
  await page.getByRole("button", { name: "Install" }).focus();
  await page.keyboard.press("Shift+Tab");
  await expect(page.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(page.getByRole("button", { name: "Terms of Service" })).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Shift+Tab");
  await expect(page.getByLabel("Open Invid Desktop when I sign in to my computer")).toBeFocused();
  await page.keyboard.press("Space");
  await expect(page.getByLabel("Open Invid Desktop when I sign in to my computer")).not.toBeChecked();
  await page.getByRole("button", { name: "Install" }).focus();
  await page.keyboard.press("Enter");
  expect((await calls(page, "install"))[0].args.options.startup).toBe(false);
});
