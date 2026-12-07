import type { Session } from "./auth";

export type Filter = "all" | "unread" | "groups" | "archived";

export interface Conversation {
  conversationId: string;
  conversationName: string;
  lastMessage: string | null;
  lastMessageAt: string | null;
  unreadCount: number;
}

export interface Message {
  id: string | number;
  message: string;
  senderId: string | number | null;
  senderUsername: string | null;
  createdAt: string;
  type: "user" | "system";
  media?: unknown[];
  pendingAttachments?: unknown[];
}

interface ConversationPage {
  conversations: Conversation[];
  hasMore: boolean;
}

interface Thread {
  conversationName: string;
  messages: Message[];
  hasMore: boolean;
}

export function listConversations(session: Session, filter: Filter, q: string, page: number, signal: AbortSignal) {
  const params = new URLSearchParams({ filter, q, page: String(page), pageSize: "24" });
  return session.get<ConversationPage>(`/messages/conversations?${params}`, signal);
}

export function openConversation(session: Session, id: string, signal: AbortSignal, before?: Message["id"]) {
  const params = new URLSearchParams({ pageSize: "40" });
  if (before !== undefined) {
    params.set("beforeMessageId", String(before));
    params.set("markRead", "false");
  }
  return session.get<Thread>(`/messages/conversations/${encodeURIComponent(id)}?${params}`, signal);
}
