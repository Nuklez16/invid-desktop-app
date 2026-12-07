import { isTauri } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";

export type UpdateState =
  | { phase: "checking" }
  | { phase: "downloading"; received: number; total: number | null }
  | { phase: "installing"; from: string; to: string }
  | { phase: "error"; stage: "check" | "download" };

/** Updates are published for the Windows installer only. */
export const updatesSupported = isTauri() && navigator.userAgent.includes("Windows");

/**
 * Checks the update feed and installs what it finds. Resolves "current" when
 * there is nothing newer, "restarting" once the installer has taken over, and
 * "failed" after reporting an error state for the user to retry or skip.
 */
export async function runStartupUpdate(report: (state: UpdateState) => void): Promise<"current" | "restarting" | "failed"> {
  report({ phase: "checking" });
  let update: Update | null;
  try {
    update = await check({ timeout: 8_000 });
  } catch {
    report({ phase: "error", stage: "check" });
    return "failed";
  }
  if (!update) return "current";

  const { currentVersion: from, version: to } = update;
  let received = 0;
  let total: number | null = null;
  report({ phase: "downloading", received, total });
  try {
    await update.downloadAndInstall((event) => {
      if (event.event === "Started") {
        total = event.data.contentLength ?? null;
      } else if (event.event === "Progress") {
        received += event.data.chunkLength;
        report({ phase: "downloading", received, total });
      } else {
        report({ phase: "installing", from, to });
      }
    }, { timeout: 120_000 });
    return "restarting";
  } catch {
    await update.close().catch(() => undefined);
    report({ phase: "error", stage: "download" });
    return "failed";
  }
}
