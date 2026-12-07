import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import logo from "../assets/brand/logo.svg";
import { Icon } from "./ui";

export function windowAction(action: "minimize" | "toggleMaximize" | "close"): void {
  if (isTauri()) void getCurrentWindow()[action]().catch(() => undefined);
}

/** The logo, wordmark and Beta tag at the start of the title bar. */
export function BrandMark() {
  return (
    <>
      <img src={logo} alt="" />
      <span class="titlebar__wordmark">Invid.au</span>
      <span class="titlebar__beta">Beta</span>
    </>
  );
}

/**
 * Minimise, maximise and close for a frameless window. `onClose` replaces the
 * plain window close, and `closeDisabled` holds the window open (setup does
 * while it is installing).
 */
export function WindowControls({ maximise = true, closeTitle, onClose, closeDisabled }: {
  maximise?: boolean;
  closeTitle?: string;
  onClose?: () => void;
  closeDisabled?: boolean;
}) {
  return (
    <div class="titlebar__window">
      <button type="button" aria-label="Minimise" onClick={() => windowAction("minimize")}><Icon name="remove" size={16} /></button>
      {maximise && (
        <button type="button" aria-label="Maximise" onClick={() => windowAction("toggleMaximize")}><span class="titlebar__square" /></button>
      )}
      <button
        type="button"
        class="titlebar__close"
        aria-label="Close"
        title={closeTitle}
        disabled={closeDisabled}
        onClick={onClose ?? (() => windowAction("close"))}
      >
        <Icon name="close" size={16} />
      </button>
    </div>
  );
}
