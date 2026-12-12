// Turns incoming voice-server messages into desktop notifications
// (community.md section 5). The text side calls `emitIncoming` (incoming.ts)
// for every live message once it has opened it; this decides with
// `shouldNotify` and shows it with `notifyVoice`. Nothing here calls Invid.au
// or changes its counts.

import { onIncomingMessage, type Incoming } from "./incoming";
import { mentionsToText, type Mentions } from "./mentions";
import { appDoNotDisturb, loadServerNotifyPrefs, notifyVoice, shouldNotify } from "./notifications";
import { memberColour } from "./permissions";
import type { VoiceClient } from "./client";
import type { TextMessage } from "./types";

/** The sealed mentions of an opened v2 message, wherever the text side puts them. */
function sealedMentions(message: TextMessage): Mentions | undefined {
  const plain = message.plain as { mentions?: Mentions } | undefined;
  return plain?.mentions;
}

const serverMentions = (message: TextMessage) => (message as TextMessage & { mentions?: Mentions | null }).mentions ?? null;

/**
 * Shows a notification for each message on `voice`'s server that should
 * have one. `open` is called when one is clicked, with its channel and
 * message: switch to Voice mode, select the channel and jump there.
 * Returns the function that stops it.
 */
export function watchVoiceNotifications(voice: VoiceClient, open: (channelId: string, messageId: number) => void): () => void {
  return onIncomingMessage((incoming: Incoming) => {
    const state = voice.state;
    const { message } = incoming;
    if (state.phase !== "connected" || !state.server || !state.me) return;
    if (incoming.serverId && incoming.serverId !== state.server.id) return;
    const channel = state.channels.find((item) => item.id === message.channelId);
    if (!channel) return;
    const server = state.server;
    const decision = shouldNotify(
      { channelId: message.channelId, authorId: message.author.id, mentions: serverMentions(message), sealedMentions: sealedMentions(message) },
      {
        me: { id: state.me.id, roleIds: state.me.roles ?? [] },
        connected: true,
        prefs: loadServerNotifyPrefs(server.id),
        visibleChannelId: voice.viewing,
        focused: typeof document !== "undefined" && document.hasFocus(),
        dnd: appDoNotDisturb(),
      },
    );
    if (!decision.notify) return;
    const plain = message.plain;
    const body = plain?.status === "ok" ? plain.body : plain?.status === "plain" || !plain ? message.body : "";
    const text = incoming.opened || plain?.status === "plain"
      ? mentionsToText(body, {
        user: (id) => {
          const member = state.members.find((item) => item.id === id);
          return member ? { name: member.username, colour: memberColour(state.roles, member) } : undefined;
        },
        role: (id) => {
          const role = state.roles.find((item) => item.id === id);
          return role ? { name: role.name, colour: role.colour ?? undefined } : undefined;
        },
      })
      : "Sent an encrypted message";
    void notifyVoice({
      serverId: server.id,
      serverName: server.name,
      channelId: channel.id,
      channelName: channel.name,
      messageId: message.id,
      author: message.author.username,
      text: text || (message.attachments.length ? "" : "Sent a message"),
      mentioned: decision.mentioned,
      onOpen: () => open(channel.id, message.id),
    });
  });
}
