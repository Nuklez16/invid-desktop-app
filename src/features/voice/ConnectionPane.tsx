import { useEffect, useRef, useState } from "preact/hooks";
import { Icon } from "../../components/ui";
import { addressOf, type Bookmark } from "../../services/voice/bookmarks";
import { serverLabel, type VoiceState } from "../../services/voice/client";
import { isDeviceKeyFailure, resetConfirmText } from "../../services/voice/deviceReset";
import { RETRY_LIMIT, type Ended, type Reconnect } from "../../services/voice/state";
import type { ConnectAuth, VoiceUi } from "./useVoiceUi";
import { sameAddress, serverInitials, serverName } from "./util";

/** Amber is in progress or recoverable, red has ended, grey waits on the computer. */
type Tone = "warn" | "danger" | "idle";

/** How a connection that isn't simply connected shows, in the pane and in brief in the sidebar. */
export interface ConnectionView {
  tone: Tone;
  /** The overline above the server's name, and the pane's accessible name. */
  title: string;
  icon: string;
  /** The small icon on the server tile. */
  badge: string;
  status: string;
  /** The status pulses while something is happening. */
  busy: boolean;
  ring: "spin" | "breathe" | "drain" | "full";
  /** The sidebar's place for channels: a label and a line. */
  label: string;
  text: string;
  /** The sidebar header's line under the server's name. */
  sub: string;
  /** The sidebar header's dot, named, while the app is still trying. */
  dot?: string;
}

const attempts = (reconnect: Reconnect) => `${reconnect.attempt} of ${RETRY_LIMIT}`;
const BACK = "Channels and people come back once you're reconnected.";

/**
 * What to show for the server on screen: an ended connection's reason, or the
 * connection being made or won back. Null when it is connected, or idle.
 */
export function connectionView(state: VoiceState, ended: Ended | null, name: string, address: string): ConnectionView | null {
  if (ended) {
    const gone = { ring: "full" as const, busy: false };
    switch (ended.kind) {
      case "gave_up":
        return {
          ...gone, tone: "danger", title: "Couldn't reconnect", icon: "error", badge: "error",
          status: ended.message || `Tried ${RETRY_LIMIT} times without success`,
          label: "Connection lost", text: BACK, sub: "Connection lost", dot: "Connection lost",
        };
      case "kicked":
        return {
          ...gone, tone: "danger", title: "Kicked", icon: "person_remove", badge: "close", status: `You were kicked from ${name}`,
          label: "Disconnected", text: "Connect again to see channels and people.", sub: "Disconnected · kicked",
        };
      case "banned":
        return {
          ...gone, tone: "danger", title: "Banned", icon: "block", badge: "block", status: `You were banned from ${name}`,
          label: "Banned", text: "You can't see this server's channels.", sub: "Banned",
        };
      case "replaced":
        return {
          ...gone, tone: "warn", title: "Connected elsewhere", icon: "devices", badge: "swap_horiz", status: "This device connected from another window",
          label: "Disconnected", text: "Connect here to see channels and people.", sub: "Disconnected · open in another window",
        };
      case "certificate":
        return {
          ...gone, tone: "danger", title: "Identity changed", icon: "gpp_maybe", badge: "warning", status: "This server's certificate changed",
          label: "Disconnected", text: "Check the server's identity to connect again.", sub: "Disconnected · certificate changed",
        };
      case "password":
        return {
          ...gone, tone: "warn", title: "Password changed", icon: "password", badge: "password",
          status: ended.wrong ? `${name} didn't accept that password` : `${name} needs its new password`,
          label: "Disconnected", text: "Enter the password to connect again.", sub: "Disconnected · password needed",
        };
    }
  }
  // Connected without its own member yet is still signing in.
  if (state.phase === "connecting" || (state.phase === "connected" && !state.me)) {
    return {
      tone: "warn", title: "Connecting", icon: "sync", badge: "sync", status: `Connecting to ${name}…`, busy: true, ring: "spin",
      label: "Connecting", text: "Channels and people show once you're connected.", sub: `Connecting · ${address}`, dot: "Connecting",
    };
  }
  const reconnect = state.reconnect;
  if (!reconnect) return null;
  if (reconnect.offline) {
    return {
      tone: "idle", title: "No internet connection", icon: "wifi_off", badge: "wifi_off", status: "Waiting for your internet connection", busy: false, ring: "breathe",
      label: "No internet", text: "Channels and people come back once you're online.", sub: "Waiting for internet", dot: "Waiting for internet",
    };
  }
  // Once an attempt after the restart failed, it reads like any other reconnect in brief.
  const failing = reconnect.attempt > 1;
  if (reconnect.restarting !== null) {
    return {
      tone: "warn", title: "Server restarting", icon: "restart_alt", badge: "restart_alt", status: `${name} is restarting`, busy: false, ring: "spin",
      label: "Server restarting", text: "Channels and people come back once the server is up.",
      sub: failing ? `Reconnecting · attempt ${attempts(reconnect)}` : "Restarting · reconnecting automatically", dot: "Reconnecting",
    };
  }
  return {
    tone: "warn", title: "Server disconnected", icon: "wifi_off", badge: "wifi_off",
    status: reconnect.trying ? `Reconnecting… attempt ${attempts(reconnect)}` : `Awaiting connect retry ${attempts(reconnect)}`,
    busy: reconnect.trying, ring: reconnect.trying ? "spin" : "drain",
    label: "Reconnecting", text: BACK, sub: `Reconnecting · attempt ${attempts(reconnect)}`, dot: "Reconnecting",
  };
}

/** The circle's length: r = 32 in a 72 box. */
const RING = 2 * Math.PI * 32;

/**
 * Voice mode's main area while the server on screen is not simply connected:
 * connecting, reconnecting, waiting for the internet or the server, or ended
 * (kicked, banned, replaced, a changed certificate or password). One card,
 * styled like the Connect card, with at most two actions.
 */
export function ConnectionPane({ ui }: { ui: VoiceUi }) {
  const { voice, state, viewed, here, ended } = ui;
  const address = viewed ? addressOf(viewed) : "";
  const name = here ? serverLabel(state) : ended ? ended.server.name || address : viewed ? serverName(viewed) : address;
  const view = connectionView(state, ended, name, address);
  const reconnect = here && !ended ? state.reconnect : null;
  const [password, setPassword] = useState("");
  const passwordField = useRef<HTMLInputElement>(null);
  // The one pane that asks for something takes the focus; the others leave it where it was.
  useEffect(() => {
    if (ended?.kind === "password") passwordField.current?.focus();
  }, [ended]);
  if (!view) return null;

  /** The ended server as saved (with its trusted certificate), for connecting again. */
  const saved = (server: Ended["server"]): Bookmark => ui.saved.find((item) => sameAddress(item, server)) ?? { ...server };
  const again = (auth?: ConnectAuth) => {
    if (!ended) return;
    const server = saved(ended.server);
    voice.dismissEnded();
    ui.connect(server, auth);
  };
  const close = () => voice.dismissEnded();
  const disconnect = () => void voice.disconnect();

  let reason: { label: string; text: string } | null = null;
  let note = "";
  let secondary: Action | null = null;
  let primary: Action | null = null;
  /** For an end that trusting or asking again may not get past: the saved server can go. */
  let remove: Action | null = null;
  let ticks = false;
  if (ended) {
    secondary = { label: "Close", icon: "close", run: close };
    switch (ended.kind) {
      case "gave_up":
        // Nothing is connected now, so "Close" only closes this. A refusal (a message) won't change by asking again.
        if (isDeviceKeyFailure(ended)) {
          // This computer's keys for the server can't be used: the way back is a new device.
          const server = saved(ended.server);
          primary = {
            label: "Reset keys for this server", icon: "key",
            run: () => ui.setConfirm({ ...resetConfirmText(name), run: () => voice.resetDeviceKeys(server) }),
          };
          note = "Resetting gives this computer a new device for this server and connects again.";
          break;
        }
        if (!ended.message) primary = { label: "Try again", icon: "refresh", run: () => voice.tryAgain() };
        // A changed identity is never connected to as saved: removing it is the way to add it afresh.
        if (ended.code === "identity") remove = { label: "Remove from saved servers", icon: "bookmark_remove", danger: true, run: () => ui.askRemove(saved(ended.server)) };
        note = ended.message ? "You can close this and connect again later." : `${name} may be offline, or your internet connection may be down.`;
        ticks = !ended.message;
        break;
      case "kicked":
        reason = ended.message ? { label: "Reason", text: ended.message } : null;
        note = "You can connect again. An admin may kick you again or ban you.";
        primary = { label: "Connect again", icon: "link", run: () => again() };
        break;
      case "banned":
        reason = ended.message ? { label: "Reason", text: ended.message } : null;
        note = "You can't connect to this server while the ban lasts. Ask its admins if you think this is a mistake.";
        primary = { label: "Remove from saved servers", icon: "bookmark_remove", run: () => ui.askRemove(saved(ended.server)) };
        break;
      case "replaced":
        note = "Only one window on a device can be connected to a server, so this one was disconnected.";
        primary = { label: "Connect here", icon: "link", run: () => again() };
        break;
      case "certificate":
        note = "That happens when the server was reinstalled, and also when someone is intercepting the connection. Only trust it if the server's owner confirms this fingerprint.";
        primary = { label: "Trust and connect", icon: "verified_user", run: () => again({ pin: ended.fingerprint }) };
        remove = { label: "Remove from saved servers", icon: "bookmark_remove", danger: true, run: () => ui.askRemove(saved(ended.server)) };
        break;
      case "password":
        note = ended.wrong ? "Check the password with the server's owner and try again." : "The password was changed while you were connected. Ask the server's owner for the new one.";
        primary = { label: "Connect", icon: "link", disabled: !password, run: () => again({ password }) };
        break;
    }
  } else if (!reconnect) {
    note = "Checking the server's identity and signing in with your Invid account.";
    secondary = { label: "Cancel", icon: "close", run: disconnect };
  } else {
    secondary = { label: "Disconnect", icon: "link_off", danger: true, run: disconnect };
    if (reconnect.offline) {
      note = `Invid Desktop can't reach the internet, so it only tries ${name} every 30 seconds. It reconnects as soon as your connection is back. Your mute and deafen stay as they were.`;
      primary = { label: "Try now", icon: "refresh", run: () => voice.retryNow() };
    } else if (reconnect.restarting !== null) {
      reason = reconnect.restarting ? { label: "Message from the server", text: reconnect.restarting } : null;
      note = "You'll be reconnected automatically and put back in your channel.";
    } else {
      note = reconnect.rejoin ? `You'll rejoin ${reconnect.rejoin} as soon as the connection is back.` : "Your mute and deafen settings stay as they were.";
      primary = { label: "Retry now", icon: "refresh", disabled: reconnect.trying, run: () => voice.retryNow() };
      ticks = true;
    }
  }
  // While restarting, the attempts show once one has failed.
  const counting = reconnect && !reconnect.offline && (reconnect.restarting === null || reconnect.attempt > 1) ? reconnect : null;

  return (
    <section class="thread thread--empty" role="region" aria-label={view.title}>
      <div class={`vstate vstate--${view.tone}`}>
        <span class="vstate__tile">
          <Ring view={view} reconnect={reconnect} />
          <span class="vstate__initials">{serverInitials(name)}</span>
          <span class="vstate__badge" aria-hidden="true"><Icon name={view.badge} size={14} fill /></span>
        </span>
        <span class="vstate__head">
          <span class="vstate__title"><Icon name={view.icon} size={16} />{view.title}</span>
          <strong>{name}</strong>
          <small>{address}</small>
        </span>
        <div class="vstate__progress">
          <p class="vstate__status" role="status" aria-live="polite">
            <span class={view.busy ? "vstate__pulse" : undefined}>{view.status}</span>
            {/* Restarting keeps its headline; the attempt is said after it. */}
            {counting && reconnect?.restarting !== null && counting.attempt > 1 && (
              <span class="vstate__attempt">{counting.trying ? `Reconnecting… attempt ${attempts(counting)}` : `Awaiting connect retry ${attempts(counting)}`}</span>
            )}
          </p>
          {counting && <Countdown reconnect={counting} />}
          {ticks && <Ticks attempt={ended ? RETRY_LIMIT + 1 : reconnect?.attempt ?? 1} />}
        </div>
        {reason && (
          <p class="vstate__quote"><span class="vstate__quote-label">{reason.label}</span>{reason.text}</p>
        )}
        {ended?.kind === "certificate" && ended.fingerprint && (
          <p class="fingerprint vstate__fingerprint" aria-label="New certificate fingerprint">{ended.fingerprint}</p>
        )}
        {ended?.kind === "password" && (
          <div class="field vstate__field">
            <label for="vstate-password">Server password</label>
            <input
              id="vstate-password"
              class="input input--lg"
              type="password"
              ref={passwordField}
              autoComplete="off"
              value={password}
              onInput={(event) => setPassword(event.currentTarget.value)}
              onKeyDown={(event) => { if (event.key === "Enter" && password) again({ password }); }}
            />
          </div>
        )}
        <p class="vstate__note">{note}</p>
        <div class="vstate__actions">
          {remove && ui.saved.some((item) => sameAddress(item, ended?.server)) && <ActionButton action={remove} />}
          {secondary && <ActionButton action={secondary} />}
          {primary && <ActionButton action={primary} primary />}
        </div>
      </div>
    </section>
  );
}

interface Action {
  label: string;
  icon: string;
  run: () => void;
  disabled?: boolean;
  /** The icon in the danger colour (Disconnect). */
  danger?: boolean;
}

function ActionButton({ action, primary }: { action: Action; primary?: boolean }) {
  return (
    <button type="button" class={`button${primary ? " button--primary" : ""}`} disabled={action.disabled} onClick={action.run}>
      <Icon name={action.icon} size={18} class={action.danger ? "vstate__danger" : undefined} />{action.label}
    </button>
  );
}

/** The ring around the server's initials: spinning, breathing, draining over the wait, or full. */
function Ring({ view, reconnect }: { view: ConnectionView; reconnect: Reconnect | null }) {
  const wait = view.ring === "drain" && reconnect?.nextAt != null && reconnect.waitMs ? { nextAt: reconnect.nextAt, waitMs: reconnect.waitMs } : null;
  return (
    <svg class="vstate__ring" viewBox="0 0 72 72" width="72" height="72" aria-hidden="true">
      <circle class="vstate__track" cx="36" cy="36" r="32" />
      {wait ? (
        // Each attempt's wait is a new animation, from where that wait is now.
        <Drain key={`${reconnect!.attempt}:${wait.nextAt}`} {...wait} />
      ) : (
        <circle
          class={`vstate__arc${view.ring === "spin" ? " vstate__arc--spin" : view.ring === "breathe" ? " vstate__pulse" : ""}`}
          cx="36"
          cy="36"
          r="32"
          stroke-dasharray={view.ring === "spin" ? `${RING * 0.25} ${RING}` : String(RING)}
        />
      )}
    </svg>
  );
}

/** The ring emptying as the wait runs out: one linear CSS animation the length of the wait, not stepped by timers. */
function Drain({ nextAt, waitMs }: { nextAt: number; waitMs: number }) {
  // Read once: a later render must not move the running animation's start.
  const [elapsed] = useState(() => Math.min(waitMs, Math.max(0, Date.now() - (nextAt - waitMs))));
  return (
    <circle
      class="vstate__arc vstate__arc--drain"
      cx="36"
      cy="36"
      r="32"
      stroke-dasharray={String(RING)}
      style={{ animationDuration: `${waitMs}ms`, animationDelay: `-${elapsed}ms` }}
    />
  );
}

/** "Next try in 12s" or "Trying now". Screen readers have the attempt line instead of a number changing each second. */
function Countdown({ reconnect }: { reconnect: Reconnect }) {
  const seconds = useSecondsUntil(reconnect.trying ? null : reconnect.nextAt);
  return (
    <p class="vstate__countdown" aria-hidden="true">{reconnect.trying || seconds === null ? "Trying now" : `Next try in ${seconds}s`}</p>
  );
}

/** Whole seconds left until `at`, re-rendering only when the number changes. */
function useSecondsUntil(at: number | null): number | null {
  const left = () => (at === null ? null : Math.max(0, Math.ceil((at - Date.now()) / 1000)));
  const [seconds, setSeconds] = useState(left);
  useEffect(() => {
    setSeconds(left());
    if (at === null) return;
    const timer = setInterval(() => setSeconds(left()), 250);
    return () => clearInterval(timer);
  }, [at]);
  return seconds;
}

/** One mark per attempt: used ones dimmed, the current one pulsing. Decorative: the status line says it. */
function Ticks({ attempt }: { attempt: number }) {
  return (
    <div class={`vstate__ticks${attempt > RETRY_LIMIT ? " is-spent" : ""}`} aria-hidden="true">
      {Array.from({ length: RETRY_LIMIT }, (_, index) => (
        <span key={index} class={`vstate__tick${index + 1 < attempt ? " is-used" : index + 1 === attempt ? " is-current vstate__pulse" : ""}`} />
      ))}
    </div>
  );
}
