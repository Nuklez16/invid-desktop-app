import { useEffect, useRef, useState } from "preact/hooks";
import logo from "../assets/brand/logo.svg";
import { Icon, errorMessage } from "../components/ui";
import { BrandMark, WindowControls } from "../components/window";
import * as native from "./native";
import type { DirCheck, SetupInfo } from "./native";

type Step =
  | { kind: "options" }
  | { kind: "installing"; percent: number; file: string | null }
  | { kind: "done"; warning: string | null }
  | { kind: "cancelled" }
  | { kind: "error"; message: string };

const MB = 1_048_576;
const POLL_MS = 200;
const STEPS = ["Options", "Install", "Finish"] as const;

/** Index of the current step in the step bar, -1 once setup closed or failed. */
function stepIndex(step: Step): number {
  switch (step.kind) {
    case "options": return 0;
    case "installing": return 1;
    case "done": return 2;
    default: return -1;
  }
}

function actionLabel(info: SetupInfo): string {
  if (!info.existing) return "Install";
  return info.existing.relation === "older" ? "Update" : "Reinstall";
}

function existingNote(info: SetupInfo): string | null {
  const existing = info.existing;
  if (!existing) return null;
  const where = "Setup installs into the same folder and keeps your sign-in and settings.";
  switch (existing.relation) {
    case "older": return `Invid Desktop v${existing.version} is installed. ${where}`;
    case "same": return `This version of Invid Desktop is already installed. ${where}`;
    case "newer": return `A newer version, v${existing.version}, is installed. Setup will replace it with v${info.version}.`;
  }
}

export function Setup() {
  const [info, setInfo] = useState<SetupInfo | null>(null);
  const [failure, setFailure] = useState<string | null>(native.available ? null : "This setup runs only on Windows.");
  const [step, setStep] = useState<Step>({ kind: "options" });
  const [dir, setDir] = useState("");
  const [dirCheck, setDirCheck] = useState<DirCheck | null>(null);
  const [startup, setStartup] = useState(true);
  const [shortcut, setShortcut] = useState(true);
  const [shortcutDone, setShortcutDone] = useState(true);
  const focusTarget = useRef<HTMLButtonElement>(null);

  function load() {
    native.setupInfo().then((loaded) => {
      setInfo(loaded);
      setDir(loaded.existing?.dir ?? loaded.defaultDir);
    }, (error) => setFailure(errorMessage(error)));
  }

  useEffect(() => {
    if (native.available) load();
  }, []);

  // Re-check the folder whenever it changes: drive space and write access.
  useEffect(() => {
    if (!dir) return undefined;
    let current = true;
    setDirCheck(null);
    native.checkDir(dir).then(
      (result) => { if (current) setDirCheck(result); },
      (error) => { if (current) setDirCheck({ ok: false, message: errorMessage(error) }); },
    );
    return () => { current = false; };
  }, [dir]);

  // After the first screen, keyboard users land on the action of each new step.
  const firstStep = useRef(true);
  useEffect(() => {
    if (firstStep.current) {
      firstStep.current = false;
      return;
    }
    focusTarget.current?.focus();
  }, [step.kind]);

  async function browse() {
    try {
      const picked = await native.browse(dir);
      if (picked) setDir(picked);
    } catch (error) {
      setDirCheck({ ok: false, message: errorMessage(error) });
    }
  }

  // Set from the click until the install settles, so a double click starts one install.
  const starting = useRef(false);

  async function startInstall() {
    if (!info || starting.current) return;
    starting.current = true;
    // The folder may have changed since it was checked (a full drive, a removed USB stick).
    const fresh = await native.checkDir(dir).catch((error): DirCheck => ({ ok: false, message: errorMessage(error) }));
    setDirCheck(fresh);
    if (!fresh.ok) {
      starting.current = false;
      return;
    }

    setShortcutDone(shortcut);
    setStep({ kind: "installing", percent: 0, file: null });
    let running = true;
    const poll = async () => {
      while (running) {
        const progress = await native.installProgress().catch(() => null);
        if (!running) return;
        if (progress) setStep({ kind: "installing", percent: Math.min(99, progress.percent), file: progress.file });
        await new Promise((resolve) => setTimeout(resolve, POLL_MS));
      }
    };
    void poll();
    try {
      const result = await native.install({ dir, startup, shortcut });
      running = false;
      setStep((current) => ({ kind: "installing", percent: 100, file: current.kind === "installing" ? current.file : null }));
      setTimeout(() => setStep({ kind: "done", warning: result.warning }), 400);
    } catch (error) {
      running = false;
      setStep({ kind: "error", message: errorMessage(error) });
    } finally {
      starting.current = false;
    }
  }

  function startAgain() {
    setStep({ kind: "options" });
    // An install that failed part-way can leave a registered copy behind.
    if (native.available) load();
  }

  const at = stepIndex(step);
  const installing = step.kind === "installing";

  return (
    <div class="app">
      <nav class="titlebar" aria-label="Setup" data-tauri-drag-region>
        <div class="titlebar__brand" data-tauri-drag-region>
          <BrandMark />
        </div>
        <div class="titlebar__space" data-tauri-drag-region />
        <WindowControls maximise={false} closeDisabled={installing} closeTitle={installing ? "Wait for setup to finish" : undefined} />
      </nav>

      <main class="setup">
        <div class="setup__card">
          <header class="setup__head">
            <img src={logo} alt="" />
            <div class="setup__heading">
              <h1 class="setup__title">{step.kind === "done" ? "Setup complete" : "Install Invid Desktop"}</h1>
              {info && (
                <span class="setup__meta">
                  Invid Desktop for Windows · v{info.version} · {(info.payloadBytes / MB).toFixed(1)} MB
                </span>
              )}
            </div>
          </header>

          <ol class="setup__steps" aria-label="Install steps">
            {STEPS.map((label, index) => {
              const state = index === at ? "current" : index < at ? "done" : "todo";
              const lit = index <= at || step.kind === "done";
              return (
                <li key={label} class={`setup__step setup__step--${state}${lit ? " is-lit" : ""}`} aria-current={index === at ? "step" : undefined}>
                  <span class="setup__step-bar" />
                  <span class="setup__step-label">{label}</span>
                </li>
              );
            })}
          </ol>

          {failure ? (
            <Outcome icon="error" tone="danger" title="Setup can't start" text={failure} />
          ) : !info ? (
            <div class="setup__loading" role="status"><span class="spinner" aria-hidden="true" /><span class="overline">Preparing setup</span></div>
          ) : step.kind === "options" ? (
            <>
              <div class="setup__body">
                <p class="setup__intro">Messages from invid.au, on your desktop. Your conversations and friends sync with your account.</p>
                {info.existing && (
                  <p class="setup__note" role="note"><Icon name="info" size={18} /><span>{existingNote(info)} If Invid Desktop is open, setup closes it first.</span></p>
                )}
                <div class="field">
                  <label for="installPath">Install location</label>
                  <div class="setup__path">
                    <input
                      id="installPath"
                      class="input input--lg setup__path-input"
                      readOnly
                      value={dir}
                      aria-invalid={dirCheck?.ok === false}
                      aria-describedby="installPathHelp"
                    />
                    <button
                      type="button"
                      class="button setup__browse"
                      onClick={() => void browse()}
                      disabled={!!info.existing}
                      title={info.existing ? "Uninstall Invid Desktop first to move it to another folder" : undefined}
                    >
                      <Icon name="folder_open" />Browse
                    </button>
                  </div>
                  <span id="installPathHelp" class={`setup__help${dirCheck?.ok === false ? " is-error" : ""}`} role={dirCheck?.ok === false ? "alert" : undefined}>
                    {dirCheck?.ok === false ? dirCheck.message : `Needs ${Math.ceil(info.installedBytes / MB)} MB of free space.`}
                  </span>
                </div>
                <div class="setup__options">
                  <Option
                    label="Open Invid Desktop when I sign in to my computer"
                    hint="Starts in the tray so you don't miss messages"
                    on={startup}
                    onChange={setStartup}
                  />
                  <Option label="Create a desktop shortcut" on={shortcut} onChange={setShortcut} />
                </div>
              </div>
              <footer class="setup__foot">
                <span class="setup__terms">
                  By installing you agree to the{" "}
                  <button type="button" class="link setup__terms-link" onClick={() => void native.openTerms().catch(() => undefined)}>Terms of Service</button>.
                </span>
                <button type="button" class="button button--ghost" onClick={() => setStep({ kind: "cancelled" })}>Cancel</button>
                <button
                  ref={focusTarget}
                  type="button"
                  class="button button--primary"
                  disabled={dirCheck?.ok === false}
                  onClick={() => void startInstall()}
                >
                  <Icon name="download" />{actionLabel(info)}
                </button>
              </footer>
            </>
          ) : step.kind === "installing" ? (
            <>
              <div class="setup__progress">
                <div class="setup__progress-head">
                  <span class="setup__progress-title" id="installingLabel">Installing Invid Desktop</span>
                  <span class="setup__percent" aria-hidden="true">{step.percent}%</span>
                </div>
                <div
                  class="progress"
                  role="progressbar"
                  aria-labelledby="installingLabel"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={step.percent}
                >
                  <div style={{ width: `${step.percent}%` }} />
                </div>
                <span class="setup__file">{step.file ?? "Preparing…"}</span>
              </div>
              <footer class="setup__foot setup__foot--end">
                <button type="button" class="button button--ghost" disabled>Cancel</button>
              </footer>
            </>
          ) : step.kind === "done" ? (
            <>
              <Outcome
                icon="check"
                tone="success"
                title="Invid Desktop is installed"
                text={`${shortcutDone ? "A shortcut is on your desktop. " : ""}Updates install automatically when the app starts.`}
                extra={step.warning}
              />
              <footer class="setup__foot setup__foot--end">
                <button type="button" class="button button--ghost" onClick={() => void native.quit()}>Close</button>
                <button
                  ref={focusTarget}
                  type="button"
                  class="button button--primary"
                  onClick={() => void native.launchApp().then(() => native.quit(), (error) => setStep({ kind: "error", message: errorMessage(error) }))}
                >
                  Launch Invid Desktop<Icon name="arrow_forward" />
                </button>
              </footer>
            </>
          ) : (
            <>
              {step.kind === "cancelled"
                ? <Outcome icon="close" tone="quiet" title="Setup closed" text="Nothing was installed." />
                : <Outcome icon="error" tone="danger" title="Setup couldn't finish" text={step.message} />}
              <footer class="setup__foot setup__foot--end">
                <button ref={focusTarget} type="button" class="button" onClick={startAgain}>
                  <Icon name="restart_alt" />Start again
                </button>
              </footer>
            </>
          )}
        </div>
      </main>
    </div>
  );
}

function Option({ label, hint, on, onChange }: { label: string; hint?: string; on: boolean; onChange: (on: boolean) => void }) {
  return (
    <label class="check setup__option">
      <input type="checkbox" checked={on} onChange={(event) => onChange(event.currentTarget.checked)} />
      <span class="check__box"><Icon name="check" size={14} /></span>
      <span class="setup__option-text">
        <span>{label}</span>
        {hint && <small>{hint}</small>}
      </span>
    </label>
  );
}

function Outcome({ icon, tone, title, text, extra }: {
  icon: string;
  tone: "success" | "quiet" | "danger";
  title: string;
  text: string;
  extra?: string | null;
}) {
  return (
    <div class="setup__outcome" role={tone === "danger" ? "alert" : "status"}>
      <span class={`setup__outcome-icon setup__outcome-icon--${tone}`}><Icon name={icon} size={tone === "success" ? 28 : 40} /></span>
      <h2 class="setup__outcome-title">{title}</h2>
      <p class="setup__outcome-text">{text}</p>
      {extra && <p class="setup__outcome-text setup__outcome-text--warn">{extra}</p>}
    </div>
  );
}
