// A hook between the text side and anything that reacts to new messages
// (desktop notifications, title-bar badges). The text side calls
// `emitIncoming` once for every message that arrives live from the server,
// after it has opened (decrypted) it; listeners never see history pages.

import type { TextMessage } from "./types";

export interface Incoming {
  /** The message as shown: `text` is the opened text, empty if it could not be opened. */
  message: TextMessage;
  /** Whether the message could be opened (decrypted). */
  opened: boolean;
  /** The voice server the message came from, set by the client that receives it. */
  serverId?: string;
}

type Handler = (incoming: Incoming) => void;

const handlers = new Set<Handler>();

/** Calls `handler` for every incoming live message. Returns a function that stops it. */
export function onIncomingMessage(handler: Handler): () => void {
  handlers.add(handler);
  return () => void handlers.delete(handler);
}

// Jumping to a message (from a notification). Voice mode selects the channel
// first; the text side registers how to scroll to and highlight the message.

type JumpHandler = (channelId: string, messageId: number) => void;
let jumpHandler: JumpHandler | null = null;
/** A jump asked for while no handler was registered, taken by the next one to register. */
let pendingJump: { channelId: string; messageId: number } | null = null;

function runJump(handler: JumpHandler, channelId: string, messageId: number): void {
  try {
    handler(channelId, messageId);
  } catch {
    // Jumping is a nicety; the channel is already on screen.
  }
}

/**
 * The text side registers how to load around and highlight a message (for
 * example when a channel pane mounts). A jump asked for before it registered
 * is handed to it at once. Returns a function that removes it.
 */
export function setJumpHandler(handler: JumpHandler): () => void {
  jumpHandler = handler;
  const pending = pendingJump;
  pendingJump = null;
  if (pending) runJump(handler, pending.channelId, pending.messageId);
  return () => { if (jumpHandler === handler) jumpHandler = null; };
}

/**
 * Asks the text side to show a message. Voice mode selects the channel
 * first; with no handler registered yet the jump waits for one.
 */
export function jumpTo(channelId: string, messageId: number): void {
  if (jumpHandler) runJump(jumpHandler, channelId, messageId);
  else pendingJump = { channelId, messageId };
}

/** Tells every listener a live message arrived. Never throws. */
export function emitIncoming(incoming: Incoming): void {
  for (const handler of handlers) {
    try {
      handler(incoming);
    } catch {
      // One listener failing never stops the others or the text side.
    }
  }
}
