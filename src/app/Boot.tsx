import logo from "../assets/brand/logo.svg";
import { Icon } from "../components/ui";
import type { UpdateState } from "./updater";

export type BootState = UpdateState | { phase: "starting" };

const megabytes = (bytes: number) => (bytes / 1_048_576).toFixed(1);

function describe(state: BootState): { title: string; sub: string } {
  switch (state.phase) {
    case "checking":
      return { title: "Checking for updates", sub: "" };
    case "downloading":
      return {
        title: "Downloading update",
        sub: state.total ? `${megabytes(state.received)} of ${megabytes(state.total)} MB` : `${megabytes(state.received)} MB`,
      };
    case "protecting":
      return { title: "Preparing your upgrade", sub: "Protecting settings and encryption keys" };
    case "installing":
      return { title: "Installing update", sub: `v${state.from} → v${state.to}` };
    case "starting":
      return { title: "Starting Invid Desktop", sub: "" };
    case "error":
      if (state.stage === "migration") return { title: "Upgrade paused", sub: "Couldn’t protect your data. Unlock your keyring and retry, or continue on this version." };
      return state.stage === "check"
        ? { title: "Couldn't check for updates", sub: "Check your connection and try again." }
        : { title: "Couldn't download the update", sub: "Check your connection and try again." };
  }
}

/** The start-up card: update check, download progress and the hand-off to the app. */
export function Boot({ state, onRetry, onSkip }: { state: BootState; onRetry: () => void; onSkip: () => void }) {
  const { title, sub } = describe(state);
  const percent = state.phase === "downloading" && state.total
    ? Math.min(100, Math.round((state.received / state.total) * 100))
    : null;

  return (
    <div class="boot">
      <div class="boot__card">
        <img src={logo} alt="" />
        <div class="boot__indicator">
          {state.phase === "error" ? (
            <Icon name="wifi_off" size={36} />
          ) : percent !== null ? (
            <div class="progress" role="progressbar" aria-label={title} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}>
              <div style={{ width: `${percent}%` }} />
            </div>
          ) : (
            <span class="spinner" aria-hidden="true" />
          )}
        </div>
        <div class="boot__text" role="status">
          <span class="overline">{title}</span>
          <span class="boot__sub">{sub}</span>
        </div>
        {state.phase === "error" && (
          <div class="boot__actions">
            <button type="button" class="button button--primary" onClick={onRetry}><Icon name="refresh" />Try again</button>
            <button type="button" class="button" onClick={onSkip}>Continue without updating</button>
          </div>
        )}
        <span class="boot__version">v{__APP_VERSION__}</span>
      </div>
    </div>
  );
}
