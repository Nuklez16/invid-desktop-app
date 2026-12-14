import { invoke, isTauri } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";

export type UpdateState =
  | { phase: "checking" }
  | { phase: "downloading"; received: number; total: number | null }
  | { phase: "installing"; from: string; to: string }
  | { phase: "protecting" }
  | { phase: "error"; stage: "check" | "download" | "migration" };

const windows = navigator.userAgent.includes("Windows");

/**
 * Updates are published for the Windows installer and for the Linux AppImage,
 * .deb and .rpm. A .deb or .rpm asks for an administrator password to install.
 */
export const updatesSupported = isTauri() && (windows || navigator.userAgent.includes("Linux"));

/**
 * Checks the update feed and installs what it finds. Resolves "current" when
 * there is nothing newer, "restarting" once the installer has taken over, and
 * "failed" after reporting an error state for the user to retry or skip.
 */
export async function runStartupUpdate(report: (state: UpdateState) => void, manual = false): Promise<"current" | "restarting" | "failed" | "available"> {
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
  // A running workspace can still change device keys and preferences.
  if (manual) {
    await update.close().catch(() => undefined);
    return "available";
  }
  let stage: "download" | "migration" = "download";
  let received = 0;
  let total: number | null = null;
  report({ phase: "downloading", received, total });
  try {
    await update.download((event) => {
      if (event.event === "Started") {
        total = event.data.contentLength ?? null;
      } else if (event.event === "Progress") {
        received += event.data.chunkLength;
        report({ phase: "downloading", received, total });
      }
    }, { timeout: 120_000 });
    // Download verifies the signed version, and install re-verifies the bytes.
    stage = "migration";
    report({ phase: "protecting" });
    const { stageHandoff } = await import("./handoff");
    await stageHandoff();
    stage = "download";
    report({ phase: "installing", from, to });
    await update.install();
  } catch {
    await update.close().catch(() => undefined);
    report({ phase: "error", stage });
    return "failed";
  }
  // The Windows installer closes and restarts the app; on Linux the new
  // version is in place and this one restarts into it.
  if (!windows) {
    try {
      await invoke("restart_after_update");
    } catch {
      report({ phase: "error", stage: "download" });
      return "failed";
    }
  }
  return "restarting";
}
