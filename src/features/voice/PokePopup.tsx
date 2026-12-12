// Pokes waiting to be read, on top of whichever mode is showing, as TeamSpeak
// shows them: who, when, and the note. Poke back sends a plain poke.

import { useState } from "preact/hooks";
import { toast, toastError } from "../../components/toast";
import { Avatar, Dialog } from "../../components/ui";
import { useVoice, type VoiceClient } from "../../services/voice/client";
import type { ReceivedPoke } from "../../services/voice/state";

const time = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });

export function PokePopup({ voice }: { voice: VoiceClient }) {
  const state = useVoice(voice);
  const [sent, setSent] = useState<Set<number>>(new Set());
  const pokes = state.pokes;
  if (!pokes.length) return null;
  const title = pokes.length === 1 ? `${pokes[0].from.name} poked you` : `${pokes.length} pokes`;
  const close = () => voice.dismissPoke();

  const pokeBack = (poke: ReceivedPoke) => {
    setSent((done) => new Set(done).add(poke.id));
    voice.poke(poke.from.id).then(
      () => toast("Poked", `${poke.from.name} gets your poke.`),
      (failure) => {
        setSent((done) => {
          const next = new Set(done);
          next.delete(poke.id);
          return next;
        });
        toastError("Couldn't poke them", failure);
      },
    );
  };

  return (
    <Dialog title={title} onClose={close} footer={<button type="button" class="button button--primary" onClick={close}>{pokes.length > 1 ? "Close all" : "Close"}</button>}>
      <ul class="vpokes" aria-label="Pokes">
        {pokes.map((poke) => {
          const member = state.members.find((item) => item.id === poke.from.id);
          const online = Boolean(member);
          return (
            <li class="vpoke" key={poke.id}>
              <Avatar name={poke.from.name} src={member?.avatar ?? null} size={36} round />
              <span class="vpoke__text">
                <span class="vpoke__head">
                  <strong>{poke.from.name}</strong>
                  <time dateTime={new Date(poke.at).toISOString()}>{time.format(poke.at)}</time>
                </span>
                {poke.note !== null && <span class="vpoke__note">{poke.note}</span>}
                {poke.note === null && !poke.unreadable && <span class="vpoke__none">Poked you</span>}
                {poke.unreadable && <span class="vpoke__none">A note came with it, but this device couldn't open it or check who sent it.</span>}
              </span>
              <span class="vpoke__actions">
                {online && voice.can("member.poke") && (
                  <button type="button" class="button button--ghost button--sm" disabled={sent.has(poke.id)} aria-label={`Poke ${poke.from.name} back`} onClick={() => pokeBack(poke)}>
                    {sent.has(poke.id) ? "Poked" : "Poke back"}
                  </button>
                )}
                {pokes.length > 1 && (
                  <button type="button" class="button button--ghost button--sm" aria-label={`Close ${poke.from.name}'s poke`} onClick={() => voice.dismissPoke(poke.id)}>Close</button>
                )}
              </span>
            </li>
          );
        })}
      </ul>
    </Dialog>
  );
}
