import { useEffect, useState } from "preact/hooks";
import logo from "../assets/brand/logo.svg";
import { relativeTime } from "../components/time";
import { toastError } from "../components/toast";
import { Icon, isAbort, useDismiss } from "../components/ui";
import type { Session } from "../services/api/auth";
import {
  listNotifications,
  openNotification,
  readAllNotifications,
  type Notification,
  type UnreadSummary,
} from "../services/api/social";
import { openSite, sitePath, windowAction } from "./native";

interface Props {
  /** Present once signed in: shows the inbox and notification controls. */
  session?: Session;
  summary?: UnreadSummary;
  onHome?: () => void;
  onSummaryChanged?: () => void;
}

const badge = (count: number) => (count > 99 ? "99+" : String(count));

export function TitleBar({ session, summary, onHome, onSummaryChanged }: Props) {
  return (
    <nav class="titlebar" aria-label="Main" data-tauri-drag-region>
      <button type="button" class="titlebar__brand" aria-label="Invid.au home" onClick={onHome}>
        <img src={logo} alt="" />
        <span class="titlebar__wordmark">Invid.au</span>
        <span class="titlebar__beta">Beta</span>
      </button>
      <div class="titlebar__space" data-tauri-drag-region />
      {session && summary && (
        <div class="titlebar__tools">
          <button type="button" class="tool is-active" aria-label="Messages" aria-current="page" title="Messages" onClick={onHome}>
            <Icon name="chat_bubble" />
            {summary.messagesUnread > 0 && <span class="tool__badge">{badge(summary.messagesUnread)}</span>}
          </button>
          <Notifications session={session} unread={summary.notificationsUnread} onChanged={onSummaryChanged!} />
        </div>
      )}
      <div class="titlebar__window">
        <button type="button" aria-label="Minimise" onClick={() => windowAction("minimize")}><Icon name="remove" size={16} /></button>
        <button type="button" aria-label="Maximise" onClick={() => windowAction("toggleMaximize")}><span class="titlebar__square" /></button>
        <button type="button" class="titlebar__close" aria-label="Close" title="Close to tray" onClick={() => windowAction("close")}><Icon name="close" size={16} /></button>
      </div>
    </nav>
  );
}

function Notifications({ session, unread, onChanged }: { session: Session; unread: number; onChanged: () => void }) {
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<Notification[] | null>(null);
  const [error, setError] = useState(false);
  useDismiss(open, () => setOpen(false));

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
    <div class="popover-anchor" data-popover>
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
