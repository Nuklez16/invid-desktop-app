import { isTauri } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { loading } from "../components/ui";

export async function applyStartupUpdate(root: HTMLElement): Promise<boolean> {
  if (!isTauri() || !navigator.userAgent.includes("Windows")) return false;

  root.className = "app app--signed-out";
  root.replaceChildren(loading("Checking for updates…"));
  let update: Update | null = null;

  try {
    update = await check({ timeout: 4_000 });
    if (!update) return false;

    root.replaceChildren(loading(`Downloading Invid Desktop ${update.version}…`));
    await update.downloadAndInstall(({ event }) => {
      if (event === "Finished") {
        root.replaceChildren(loading("Installing update…"));
      }
    }, { timeout: 60_000, restartAfterInstall: true });
    return true;
  } catch {
    // A network or installer failure should still let the current app start.
    await update?.close().catch(() => undefined);
    return false;
  }
}
