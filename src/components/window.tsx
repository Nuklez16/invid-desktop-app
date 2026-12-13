import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import logo from "../assets/brand/logo.svg";

function windowAction(action: "minimize" | "toggleMaximize" | "close"): void {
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
      <button type="button" title="Minimise" aria-label="Minimise" onClick={() => windowAction("minimize")}>
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true"><path d="M0 5.5h10" /></svg>
      </button>
      {maximise && (
        <button type="button" title="Maximise" aria-label="Maximise" onClick={() => windowAction("toggleMaximize")}>
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true"><rect x=".5" y=".5" width="9" height="9" rx="1" /></svg>
        </button>
      )}
      <button
        type="button"
        class="titlebar__close"
        aria-label="Close"
        title={closeTitle}
        disabled={closeDisabled}
        onClick={onClose ?? (() => windowAction("close"))}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true"><path d="M.5 .5l9 9M9.5 .5l-9 9" /></svg>
      </button>
    </div>
  );
}
