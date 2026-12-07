import { invoke, isTauri } from "@tauri-apps/api/core";

/** An installation of Invid Desktop found in the NSIS uninstall key. */
export interface ExistingInstall {
  version: string;
  dir: string;
  /** How the installed version compares with the one this setup carries. */
  relation: "older" | "same" | "newer";
}

/** Fixed facts about this setup, measured when it was built. */
export interface SetupInfo {
  version: string;
  /** Size of the embedded NSIS installer. */
  payloadBytes: number;
  /** Bytes a fresh install leaves in the install folder. */
  installedBytes: number;
  /** The NSIS template's per-user default, %LOCALAPPDATA%\<product>. */
  defaultDir: string;
  existing: ExistingInstall | null;
}

export type DirCheck = { ok: true } | { ok: false; message: string };

export interface InstallOptions {
  dir: string;
  /** Register the same "open when I sign in" entry as the app's own setting. */
  startup: boolean;
  shortcut: boolean;
}

export interface Progress {
  percent: number;
  /** The file most recently written in the install folder, if any yet. */
  file: string | null;
}

export interface InstallResult {
  /** Set when the app installed but the sign-in entry could not be changed. */
  warning: string | null;
}

export const available = isTauri();

export const setupInfo = () => invoke<SetupInfo>("setup_info");
export const checkDir = (dir: string) => invoke<DirCheck>("check_dir", { dir });
/** Opens the folder picker. Resolves null when the user closes it. */
export const browse = (dir: string) => invoke<string | null>("browse", { dir });
export const install = (options: InstallOptions) => invoke<InstallResult>("install", { options });
export const installProgress = () => invoke<Progress>("install_progress");
export const launchApp = () => invoke<void>("launch_app");
export const openTerms = () => invoke<void>("open_terms");
export const quit = () => invoke<void>("quit");
