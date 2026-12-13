import { useEffect, useRef, useState } from "preact/hooks";
import { relativeTime } from "../components/time";
import { toastError } from "../components/toast";
import { Icon, isAbort, useDismiss } from "../components/ui";
import { BrandMark, WindowControls } from "../components/window";
import { voiceSupported } from "../features/voice/Connections";
import type { Session } from "../services/api/auth";
import {
  listNotifications,
  openNotification,
  readAllNotifications,
  type Notification,
  type UnreadSummary,
} from "../services/api/social";
import { useVoice, type VoiceClient } from "../services/voice/client";
import { openSite, sitePath } from "./native";

interface Props {
  /** Present once signed in: shows the inbox and notification controls. */
  session?: Session;
  summary?: UnreadSummary;
  onHome?: () => void;
  onSummaryChanged?: () => void;
  /** Which of the two modes is on screen. */
  mode?: "messages" | "voice";
  /** The voice server connection, where the WebView can do voice. */
  voice?: VoiceClient;
  onOpenVoice?: () => void;
}

const badge = (count: number) => (count > 99 ? "99+" : String(count));

/** Unread mentions in every channel and thread of the connected voice server. */
const voiceMentions = (reads: Record<string, { mentions: number }>) => Object.values(reads).reduce((sum, read) => sum + (read.mentions > 0 ? read.mentions : 0), 0);

export function TitleBar({ session, summary, onHome, onSummaryChanged, mode = "messages", voice, onOpenVoice }: Props) {
  return (
    <nav class="titlebar" aria-label="Main" data-tauri-drag-region>
      <button type="button" class="titlebar__brand" aria-label="Invid.au home" onClick={onHome}>
        <BrandMark />
      </button>
      <div class="titlebar__space" data-tauri-drag-region />
      {session && summary && (
        <div class="titlebar__tools">
          <button
            type="button"
            class={`tool${mode === "messages" ? " is-active" : ""}`}
            aria-label="Messages"
            aria-current={mode === "messages" ? "page" : undefined}
            title="Messages (Ctrl+1)"
            onClick={onHome}
          >
            <Icon name="chat_bubble" />
            {summary.messagesUnread > 0 && <span class="tool__badge">{badge(summary.messagesUnread)}</span>}
          </button>
          {voice && voiceSupported && <VoiceTool voice={voice} active={mode === "voice"} onOpen={onOpenVoice!} />}
          <Notifications session={session} unread={summary.notificationsUnread} onChanged={onSummaryChanged!} />
        </div>
      )}
      <WindowControls closeTitle="Close to tray" />
    </nav>
  );
}

/** Switches to Voice mode. A dot shows a voice server is connected, whichever mode is on screen. */
function VoiceTool({ voice, active, onOpen }: { voice: VoiceClient; active: boolean; onOpen: () => void }) {
  const state = useVoice(voice);
  const phase = state.phase;
  // Unread mentions across the connected server (the server's counts), apart from Invid.au's badges.
  const mentions = phase === "connected" ? voiceMentions(state.reads) : 0;
  // Amber while connecting or winning a lost connection back, grey while the computer is offline; said in the tooltip too.
  const offline = Boolean(state.reconnect?.offline);
  // Red once reconnecting gave up, until that is closed.
  const lost = phase === "idle" && state.ended?.kind === "gave_up";
  const status = lost ? " · connection lost" : phase === "reconnecting" ? (offline ? " · waiting for internet" : " · reconnecting") : phase === "connecting" ? " · connecting" : "";
  return (
    <button
      type="button"
      class={`tool${active ? " is-active" : ""}${phase !== "idle" || lost ? " is-live" : ""}`}
      aria-label="Voice"
      aria-current={active ? "page" : undefined}
      title={mentions ? `Voice (Ctrl+2): ${mentions} unread ${mentions === 1 ? "mention" : "mentions"}` : `Voice (Ctrl+2)${status}`}
      onClick={onOpen}
    >
      <Icon name="lan" />
      {mentions > 0
        ? <span class="tool__badge tool__badge--voice" data-voice-mentions={mentions}>{badge(mentions)}</span>
        : (phase !== "idle" || lost) && <span class={`tool__dot${lost ? " tool__dot--danger" : phase === "connected" ? "" : offline ? " tool__dot--offline" : " tool__dot--waiting"}`} />}
    </button>
  );
}

function Notifications({ session, unread, onChanged }: { session: Session; unread: number; onChanged: () => void }) {
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<Notification[] | null>(null);
  const [error, setError] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useDismiss(open, () => setOpen(false), root);

  useEffect(() => {
    if (!open) return undefined;
    const view = new AbortController();
    setError(false);
    listNotifications(session, view.signal).then(setItems, (failure) => {
      if (!isAbort(failure)) setError(true);
    });
    return () => view.abort();
  }, [open, unread]);

  function activate(item: Notification) {
    const path = sitePath(item.ui?.link);
    if (path) openSite(path);
    setItems((rows) => rows && rows.map((row) => (row.id === item.id ? { ...row, is_read: 1 } : row)));
    openNotification(session, item.id).then(onChanged, () => undefined);
  }

  function readAll() {
    readAllNotifications(session).then(() => {
      setItems((rows) => rows && rows.map((row) => ({ ...row, is_read: 1 })));
      onChanged();
    }, (failure) => toastError("Couldn't mark notifications read", failure));
  }

  return (
    <div class="popover-anchor" ref={root}>
      <button
        type="button"
        class={`tool${open ? " is-open" : ""}`}
        aria-label="Notifications"
        aria-expanded={open}
        title="Notifications"
        onClick={() => setOpen(!open)}
      >
        <Icon name="notifications" />
        {unread > 0 && <span class="tool__badge">{badge(unread)}</span>}
      </button>
      {open && (
        <div class="popover notifications" role="dialog" aria-label="Notifications">
          <div class="notifications__head">
            <span>Notifications</span>
            {unread > 0 && <button type="button" class="link" onClick={readAll}>Mark all read</button>}
          </div>
          <div class="notifications__list">
            {error && <p class="notifications__note">Notifications could not be loaded.</p>}
            {!error && !items && <p class="notifications__note">Loading…</p>}
            {!error && items?.length === 0 && <p class="notifications__note">You're all caught up.</p>}
            {!error && items?.map((item) => {
              const isUnread = !Number(item.is_read);
              return (
                <button type="button" key={item.id} class="notification" onClick={() => activate(item)}>
                  <span class="notification__icon"><Icon name={item.category?.icon || "notifications"} size={18} fill /></span>
                  <span class="notification__text">
                    <span class={isUnread ? "is-unread" : ""}>{item.ui?.text || "You have a new notification."}</span>
                    <small>{relativeTime(item.created_at)}</small>
                  </span>
                  {isUnread && <span class="notification__dot" />}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
