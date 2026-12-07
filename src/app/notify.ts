import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import type { Session } from "../services/api/auth";
import { listConversations, type Conversation } from "../services/api/messages";
import { playMessageSound, type Prefs } from "./prefs";

let announced = "";

async function toast(title: string, body: string): Promise<void> {
  if (!(await isPermissionGranted()) && (await requestPermission()) !== "granted") return;
  sendNotification({ title, body });
}

/**
 * Called when the unread count has gone up. Finds the conversation that
 * caused it and, unless that conversation is muted, plays the sound and,
 * while the window is not in front, shows a desktop notification and flashes
 * the taskbar button.
 */
export async function announceNewMessage(session: Session, prefs: Prefs, signal: AbortSignal): Promise<void> {
  let latest: Conversation | undefined;
  try {
    const { conversations } = await listConversations(session, "unread", "", 1, signal);
    latest = conversations
      .filter((row) => row.unreadCount > 0 && row.lastSenderId !== session.user.id)
      .sort((a, b) => (b.lastMessageAt ?? "").localeCompare(a.lastMessageAt ?? ""))[0];
  } catch {
    if (signal.aborted || prefs.muted) return;
    // The count went up but the list did not load: still worth a sound.
    playMessageSound(prefs);
    return;
  }
  if (prefs.muted || !latest || latest.isMuted) return;

  const key = `${latest.conversationId}:${latest.lastMessageAt}`;
  if (key === announced) return;
  announced = key;

  playMessageSound(prefs);
  if (!isTauri() || document.hasFocus()) return;

  if (prefs.desktop) {
    const sender = latest.lastSenderUsername ?? latest.conversationName;
    const title = latest.conversationType === "group" ? `${sender} (${latest.conversationName})` : sender;
    const text = latest.lastMessage?.trim() || "Sent an attachment";
    void toast(title, text.length > 180 ? `${text.slice(0, 179)}…` : text).catch(() => undefined);
  }
  if (prefs.flash) {
    void getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(() => undefined);
  }
}
