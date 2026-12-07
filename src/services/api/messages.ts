import type { Session } from "./auth";

export type Filter = "all" | "unread" | "groups" | "archived";
export type Presence = "online" | "idle" | "offline";

export interface Person {
  id: number;
  username: string;
  avatar?: string | null;
  presence?: Presence;
  lastSeen?: string | null;
}

export interface Participant extends Person {
  isCurrentUser?: boolean;
  isOwner?: boolean;
}

export interface Conversation {
  conversationId: string;
  conversationName: string;
  conversationType: "direct" | "group" | null;
  lastMessage: string | null;
  lastMessageAt: string | null;
  /** The message the row shows (null before servers send it, or with no message). */
  lastMessageId?: number | null;
  lastMessageType: "user" | "system";
  lastSenderId: number | null;
  lastSenderUsername: string | null;
  unreadCount: number;
  presence: Presence | null;
  isPinned: boolean;
  isMuted: boolean;
  isArchived: boolean;
  hasMention: boolean;
  participants: Person[];
  primaryParticipant: Person | null;
}

export interface Media {
  url: string;
  attachmentId: number | null;
  type: string;
}

export type Reactions = Record<string, { count: number; userIds: number[] }>;

export interface Message {
  id: number;
  message: string;
  deleted?: boolean;
  editedAt?: string | null;
  media?: Media[];
  pendingAttachments?: unknown[];
  senderId: number | null;
  senderUsername: string | null;
  senderAvatar?: string | null;
  createdAt: string;
  type?: "user" | "system";
  clientMsgId?: string | null;
  reactions?: Reactions;
  replyTo?: { id: number; senderUsername: string | null; preview: string; deleted?: boolean } | null;
  /** Set locally while a send is in flight. */
  sending?: boolean;
}

export interface Thread {
  conversationId: string;
  conversationName: string;
  conversationType: "direct" | "group" | null;
  participants: Participant[];
  messages: Message[];
  hasMore: boolean;
  readCursors: Record<string, number | null>;
  isArchived: boolean;
  isPinned: boolean;
  isMuted: boolean;
  isOwner: boolean;
  blockedEither: boolean;
  blockedByMe: boolean;
  accountDeleted: boolean;
  previousReadMessageId: number | null;
  capabilities?: { reactionSet?: string[] };
}

export type ThreadState = "archive" | "unarchive" | "pin" | "unpin" | "mute" | "unmute";

const thread = (id: string) => `/messages/conversations/${encodeURIComponent(id)}`;
/** Ties a message drawn before the server has it to the saved copy. */
export const clientMsgId = () => `desktop-${Date.now()}-${Math.random().toString(36).slice(2)}`;

export function listConversations(session: Session, filter: Filter, q: string, page: number, signal: AbortSignal) {
  const params = new URLSearchParams({ filter, page: String(page), pageSize: "50" });
  if (q) params.set("q", q);
  return session.request<{ conversations: Conversation[]; hasMore: boolean }>(`/messages/conversations?${params}`, { signal });
}

export function openConversation(
  session: Session,
  id: string,
  signal: AbortSignal,
  { before, markRead = true }: { before?: number; markRead?: boolean } = {},
) {
  const params = new URLSearchParams({ pageSize: "50" });
  if (before !== undefined) params.set("beforeMessageId", String(before));
  if (before !== undefined || !markRead) params.set("markRead", "false");
  return session.request<Thread>(`${thread(id)}?${params}`, { signal });
}

/** Photo types and limits the server accepts (utils/dm/dmMediaUpload.js, services/dm/dmConstants.js). */
export const IMAGE_TYPES = ["image/jpeg", "image/png", "image/webp", "image/gif"];
export const MAX_IMAGES = 4;
export const MAX_IMAGE_BYTES = 10 * 1024 * 1024;

/**
 * Uploads photos for a message. The server re-encodes each one and answers
 * with a URL signed for this account, which `sendMessage` then attaches.
 */
export async function uploadImages(session: Session, files: File[]): Promise<string[]> {
  const form = new FormData();
  for (const file of files) form.append("media", file, file.name);
  const result = await session.request<{ files: { url: string }[] }>("/messages/media/upload", { form, timeout: 120_000 });
  return result.files.map((file) => file.url);
}

export function sendMessage(
  session: Session,
  conversationId: string,
  message: string,
  { replyToMessageId, mediaUrls = [], id = clientMsgId() }: { replyToMessageId?: number; mediaUrls?: string[]; id?: string } = {},
) {
  const sent = session.request<Message>("/messages/send", {
    body: { conversationId, message, mediaUrls, clientMsgId: id, ...(replyToMessageId ? { replyToMessageId } : {}) },
  });
  return { clientMsgId: id, sent };
}

/**
 * Marks a conversation read up to `upToMessageId`, the newest message this
 * window has shown, so one that arrived since stays unread and is still
 * announced. Without it the server marks the whole thread read.
 */
export function markRead(session: Session, id: string, upToMessageId?: number | null) {
  return session.request(`${thread(id)}/mark-read`, {
    method: "POST",
    ...(upToMessageId ? { body: { up_to_message_id: upToMessageId } } : {}),
  });
}

export function compose(session: Session, recipients: string[], message: string) {
  return session.request<{ conversationId: string; reused: boolean }>("/messages/compose", {
    body: { clientMsgId: clientMsgId(), recipients, message },
  });
}

export async function searchRecipients(session: Session, q: string, signal: AbortSignal): Promise<Person[]> {
  const found = await session.request<{ users: Person[] }>(
    `/messages/compose/search-users?q=${encodeURIComponent(q)}`,
    { signal },
  );
  return found.users ?? [];
}

export function setThreadState(session: Session, id: string, action: ThreadState) {
  return session.request(`${thread(id)}/${action}`, { method: "POST" });
}

export function editMessage(session: Session, id: string, messageId: number, message: string) {
  return session.request<{ message: string; editedAt: string }>(`${thread(id)}/messages/${messageId}`, {
    method: "PATCH",
    body: { message },
  });
}

export function deleteMessage(session: Session, id: string, messageId: number) {
  return session.request(`${thread(id)}/messages/${messageId}`, { method: "DELETE" });
}

export function toggleReaction(session: Session, id: string, messageId: number, emoji: string) {
  return session.request<{ reactions: Reactions }>(`${thread(id)}/messages/${messageId}/reactions`, { body: { emoji } });
}

export function addParticipants(session: Session, id: string, usernames: string[]) {
  return session.request<{ addedUsernames: string[] }>(`${thread(id)}/participants`, { body: { usernames } });
}

export function leaveConversation(session: Session, id: string) {
  return session.request(`${thread(id)}/leave`, { method: "POST" });
}

export function setBlocked(session: Session, userId: number, blocked: boolean) {
  return session.request(`/users/${userId}/${blocked ? "block" : "unblock"}`, { method: "POST" });
}
