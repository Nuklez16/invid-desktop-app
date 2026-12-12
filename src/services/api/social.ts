import type { Session } from "./auth";
import type { Person, Presence } from "./messages";

interface FriendRow {
  id: number;
  username: string;
  avatarUrl: string | null;
  presence: Presence;
  lastSeen: string | null;
}

export interface FriendRequest extends Person {
  requestSent: string;
  notificationId: number | null;
}

const person = (row: FriendRow): Person => ({
  id: row.id,
  username: row.username,
  avatar: row.avatarUrl,
  presence: row.presence,
  lastSeen: row.lastSeen,
});

export async function listFriends(session: Session, signal: AbortSignal): Promise<Person[]> {
  const data = await session.request<{ friends: FriendRow[] }>(
    `/user/${encodeURIComponent(session.user.username)}/friends`,
    { signal },
  );
  return (data.friends ?? []).map(person);
}

export async function listFriendRequests(session: Session, signal: AbortSignal): Promise<FriendRequest[]> {
  const data = await session.request<{ pendingRequests: (FriendRow & Omit<FriendRequest, keyof Person>)[] }>(
    "/friends/pending",
    { signal },
  );
  return (data.pendingRequests ?? []).map((row) => ({
    ...person(row),
    requestSent: row.requestSent,
    notificationId: row.notificationId,
  }));
}

export function answerFriendRequest(session: Session, request: FriendRequest, accept: boolean) {
  return session.request(`/friends/${accept ? "accept" : "reject"}`, {
    body: { friendUsername: request.username, notificationId: request.notificationId ?? undefined },
  });
}

export interface Notification {
  id: number;
  is_read: number | boolean;
  created_at: string;
  category?: { icon?: string } | null;
  ui?: { text?: string; link?: string | null } | null;
}

export async function listNotifications(session: Session, signal: AbortSignal): Promise<Notification[]> {
  const data = await session.request<{ items: Notification[] }>("/notifications?limit=25", { signal });
  return data.items ?? [];
}

/** Marks the row read and, for a request, dealt with: what opening it on the site does. */
export function openNotification(session: Session, id: number) {
  return session.request(`/notifications/${id}/open`, { method: "POST" });
}

export function readAllNotifications(session: Session) {
  return session.request("/notifications/read-all", { method: "POST" });
}

export interface UnreadSummary {
  notificationsUnread: number;
  messagesUnread: number;
}

export function unreadSummary(session: Session, signal: AbortSignal) {
  return session.request<UnreadSummary>("/unread-summary", { signal });
}

/**
 * Keeps the person online. `active` says whether they are using the computer;
 * the platform turns them idle once it has gone its idle period without one.
 */
export function heartbeat(session: Session, active: boolean) {
  return session.request("/presence/heartbeat", { method: "POST", body: { active } });
}

export function goOffline(session: Session, timeout?: number) {
  return session.request("/presence/offline", { method: "POST", timeout });
}
