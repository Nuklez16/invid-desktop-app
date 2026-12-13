// A channel's pinned messages (community.md section 6), beside its chat:
// newest pin first, each with a way to jump to it and, for people who manage
// messages, to unpin it. The `pins` event reloads the list.

import { nameColour } from "../../services/voice/permissions";
import { useEffect, useState } from "preact/hooks";
import { clockTime } from "../../components/time";
import { toastError } from "../../components/toast";
import { Avatar, Icon, IconButton, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import type { TextMessage } from "../../services/voice/types";
import { RichText, sealedText, textOf } from "./Chat";
import { MentionText, useMentionResolver } from "./MentionPicker";
import { act, iso } from "./util";

export function PinsPanel({ voice, state, channelId, name, onJump, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channelId: string;
  name: string;
  onJump: (message: TextMessage) => void;
  onClose: () => void;
}) {
  const [pins, setPins] = useState<TextMessage[] | null>(null);
  const changed = state.pinsChanged[channelId] ?? 0;
  const manage = voice.canIn(voice.parentOf(channelId), "text.manage");
  const resolve = useMentionResolver(state);
  const self = state.me ? { id: state.me.id, roleIds: state.me.roles ?? [] } : undefined;

  useEffect(() => {
    let live = true;
    voice.pins(channelId).then((list) => { if (live) setPins(list); }, (failure) => {
      if (!live) return;
      setPins([]);
      toastError("Couldn't load the pinned messages", failure);
    });
    return () => { live = false; };
  }, [channelId, changed, state.keysTick]);

  return (
    <aside class="vside" aria-label="Pinned messages">
      <header class="vside__head">
        <Icon name="push_pin" size={18} />
        <strong>Pinned messages</strong>
        <IconButton icon="close" label="Close pinned messages" onClick={onClose} />
      </header>
      <div class="vside__list">
        {pins === null && <Spinner label="Loading pinned messages" />}
        {pins?.length === 0 && <p class="vside__empty">Nothing is pinned in {name} yet.{manage ? " Pin a message from its menu." : ""}</p>}
        {pins?.map((message) => {
          const read = textOf(message.body, message.plain);
          return (
            <article key={message.id} class="vpin" aria-label={`Pinned message from ${message.author.username}`}>
              <header class="vpin__meta">
                <Avatar name={message.author.username} src={message.author.avatar} size={20} round />
                <strong style={{ color: nameColour(state, message.author.id) }}>{message.author.username}</strong>
                <small title={new Date(message.createdAt).toLocaleString()}>{new Date(message.createdAt).toLocaleDateString()} {clockTime(iso(message.createdAt))}</small>
              </header>
              <p class={`vpin__text${read.state === "waiting" || read.state === "failed" ? " is-sealed" : ""}`}>
                {read.state === "waiting" || read.state === "failed"
                  ? sealedText(read)
                  : read.body
                    ? <MentionText body={read.body} resolve={resolve} me={self} highlight={false} renderText={(part) => <RichText body={part} emojis={state.emojis} voice={voice} />} />
                    : message.attachments.length ? `${message.attachments.length === 1 ? "An attachment" : `${message.attachments.length} attachments`}` : ""}
              </p>
              <footer class="vpin__actions">
                <button type="button" class="button button--sm button--ghost" onClick={() => onJump(message)}>Jump</button>
                {manage && (
                  <button type="button" class="button button--sm button--ghost" onClick={() => act("Couldn't unpin the message", voice.pin(message.id, false))}>
                    Unpin
                  </button>
                )}
              </footer>
            </article>
          );
        })}
      </div>
    </aside>
  );
}
