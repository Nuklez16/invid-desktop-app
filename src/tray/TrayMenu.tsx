import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import logo from "../assets/brand/logo.svg";
import { openAtSignIn } from "../app/native";
import { loadPrefs, onPrefsChanged, savePrefs } from "../app/prefs";
import { updatesSupported } from "../app/updater";
import { Icon } from "../components/ui";

type Action = "open" | "updates" | "quit" | "hide";

/** Hands an action to the app process, which also hides this menu. */
const act = (action: Action) => {
  if (isTauri()) void invoke("tray_menu", { action }).catch(() => undefined);
};


/**
 * The tray icon's right-click menu. It is its own small window so that it
 * can wear the app's colours: a native tray menu follows the system theme.
 * The settings it changes live in local storage, which it shares with the
 * main window.
 */
export function TrayMenu() {
  const [muted, setMuted] = useState(() => loadPrefs().muted);
  const [startup, setStartup] = useState<boolean | null>(null);
  const box = useRef<HTMLDivElement>(null);

  function refresh() {
    setMuted(loadPrefs().muted);
    if (openAtSignIn.available) void openAtSignIn.get().then(setStartup, () => setStartup(null));
  }

  useEffect(() => {
    refresh();
    // The window is reused: read the settings again each time it opens.
    const opened = () => {
      refresh();
      box.current?.focus();
    };
    window.addEventListener("focus", opened);
    const off = onPrefsChanged((prefs) => setMuted(prefs.muted));
    return () => {
      window.removeEventListener("focus", opened);
      off();
    };
  }, []);

  // The window takes the menu's size; Rust places it by that size. Measured
  // again whenever the menu changes size: the first layout comes before the
  // fonts load, when the icons are still words and the rows wrap taller, and
  // a window sized then kept a gap below the last item.
  useLayoutEffect(() => {
    const menu = box.current;
    if (!isTauri() || !menu) return undefined;
    let last = "";
    const fit = () => {
      const { width, height } = menu.getBoundingClientRect();
      const size = `${Math.ceil(width)}x${Math.ceil(height)}`;
      if (size === last) return;
      last = size;
      void getCurrentWindow().setSize(new LogicalSize(Math.ceil(width), Math.ceil(height))).catch(() => undefined);
    };
    fit();
    const watcher = new ResizeObserver(fit);
    watcher.observe(menu);
    void document.fonts.ready.then(fit);
    return () => watcher.disconnect();
  }, []);

  function toggleMute() {
    const prefs = loadPrefs();
    savePrefs({ ...prefs, muted: !prefs.muted });
    setMuted(!prefs.muted);
    act("hide");
  }

  async function toggleStartup() {
    const on = !startup;
    try {
      await openAtSignIn.set(on);
      setStartup(on);
    } catch {
      // The setting stays as it was; the next open reads it again.
    }
    act("hide");
  }

  function onKey(event: KeyboardEvent) {
    const items = [...box.current!.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "Escape") {
      act("hide");
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      items[(at + step + items.length) % items.length]?.focus();
    }
  }

  return (
    <div ref={box} class="tray menu" role="menu" aria-label="Invid Desktop" tabIndex={-1} onKeyDown={onKey} onContextMenu={(event) => event.preventDefault()}>
      <div class="tray__brand">
        <img src={logo} alt="" />
        <strong>Invid Desktop</strong>
        <small>v{__APP_VERSION__}</small>
      </div>
      <span class="menu__rule" role="separator" />
      <button type="button" role="menuitem" class="menu__item menu__item--sm" onClick={() => act("open")}>
        <Icon name="open_in_new" size={18} />
        <span class="tray__label">Open Invid Desktop</span>
      </button>
      <span class="menu__rule" role="separator" />
      <button type="button" role="menuitemcheckbox" aria-checked={muted} class="menu__item menu__item--sm" onClick={toggleMute}>
        <Icon name={muted ? "notifications_off" : "notifications"} size={18} />
        <span class="tray__label">Mute notifications</span>
        <span class={`tray__check${muted ? " is-on" : ""}`}><Icon name="check" size={14} /></span>
      </button>
      {openAtSignIn.available && startup !== null && (
        <button type="button" role="menuitemcheckbox" aria-checked={startup} class="menu__item menu__item--sm" onClick={() => void toggleStartup()}>
          <Icon name="rocket_launch" size={18} />
          <span class="tray__label">Open when I sign in</span>
          <span class={`tray__check${startup ? " is-on" : ""}`}><Icon name="check" size={14} /></span>
        </button>
      )}
      {updatesSupported && (
        <button type="button" role="menuitem" class="menu__item menu__item--sm" onClick={() => act("updates")}>
          <Icon name="update" size={18} />
          <span class="tray__label">Check for updates…</span>
        </button>
      )}
      <span class="menu__rule" role="separator" />
      <button type="button" role="menuitem" class="menu__item menu__item--sm is-danger" onClick={() => act("quit")}>
        <Icon name="close" size={18} />
        <span class="tray__label">Quit Invid Desktop</span>
      </button>
    </div>
  );
}
