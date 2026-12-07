import { isTauri } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";

/** Resolves true when an update is installing and the app is about to restart. */
export async function applyStartupUpdate(status: (label: string) => void): Promise<boolean> {
  if (!isTauri() || !navigator.userAgent.includes("Windows")) return false;

  status("Checking for updates");
  let update: Update | null = null;

  try {
    update = await check({ timeout: 4_000 });
    if (!update) return false;

    status(`Downloading Invid Desktop ${update.version}`);
    await update.downloadAndInstall(({ event }) => {
      if (event === "Finished") status("Installing update");
    }, { timeout: 60_000, restartAfterInstall: true });
    return true;
  } catch {
    // A network or installer failure should still let the current app start.
    await update?.close().catch(() => undefined);
    return false;
  }
}
