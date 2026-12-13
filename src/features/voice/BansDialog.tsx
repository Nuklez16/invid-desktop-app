// Server switcher → Bans (member.ban): who is banned, by whom, why and when, with
// Unban. The list is loaded on opening and kept current by the `bans` event.

import { useEffect, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { Dialog, EmptyState, errorMessage, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";

const banDate = (at: number) => new Date(at).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "numeric", minute: "2-digit" });

export function BansDialog({ voice, state, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const [error, setError] = useState("");
  const [filter, setFilter] = useState("");
  useEffect(() => {
    voice.loadBans().catch((failure) => setError(errorMessage(failure)));
  }, []);
  const bans = state.bans;
  const term = filter.trim().toLowerCase();
  const shown = bans?.filter((ban) => !term || ban.username.toLowerCase().includes(term) || ban.reason.toLowerCase().includes(term));

  return (
    <Dialog title="Bans" onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Close</button>}>
      <div class="vbans">
        {bans && bans.length > 5 && (
          <input class="input" type="search" placeholder="Search bans" aria-label="Search bans" value={filter} onInput={(event) => setFilter(event.currentTarget.value)} />
        )}
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
        {!bans && !error && <Spinner label="Loading bans" />}
        {bans?.length === 0 && <EmptyState icon="gavel" title="Nobody is banned" sub="People you ban from the server show here, and can be unbanned." />}
        {shown && shown.length > 0 && (
          <ul class="vbans__list" aria-label="Banned people">
            {shown.map((ban) => (
              <li class="vban" key={ban.memberId}>
                <span class="vban__text">
                  <strong>{ban.username}</strong>
                  <small>Banned {banDate(ban.createdAt)}{ban.bannedBy ? ` by ${ban.bannedBy}` : ""}</small>
                  <span class="vban__reason">{ban.reason ? ban.reason : <em>No reason given</em>}</span>
                </span>
                <button
                  type="button"
                  class="button button--ghost button--sm"
                  aria-label={`Unban ${ban.username}`}
                  onClick={() => onConfirm({
                    title: "Unban",
                    body: `Unban ${ban.username}? They can connect to the server again.`,
                    label: "Unban",
                    run: () => voice.unban(ban.memberId),
                  })}
                >Unban</button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
