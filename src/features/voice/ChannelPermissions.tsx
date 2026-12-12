// A channel's permission overrides (channel.manage): for everyone or a role,
// each channel key is Allowed, Denied, or left to Inherit from the server
// permissions. Resolution is Discord's: everyone's override first, then all
// of a person's roles' overrides together.

import { useEffect, useLayoutEffect, useState } from "preact/hooks";
import { Dialog, errorMessage, Icon } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { ADMIN_ROLE, CHANNEL_GROUPS, EVERYONE_ROLE } from "../../services/voice/permissions";
import type { Channel } from "../../services/voice/types";
import { RoleDot } from "./RolesDialog";

type Setting = "allow" | "inherit" | "deny";

const SETTINGS: { id: Setting; icon: string; label: string }[] = [
  { id: "deny", icon: "close", label: "Deny" },
  { id: "inherit", icon: "remove", label: "Inherit" },
  { id: "allow", icon: "check", label: "Allow" },
];

export function ChannelPermissionsDialog({ voice, state, channel, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  onClose: () => void;
}) {
  const overrides = state.overrides[channel.id] ?? [];
  // Admin holds everything whatever a channel says, so it has no override.
  const targets = [...state.roles].filter((role) => role.id !== ADMIN_ROLE).sort((a, b) => b.position - a.position);
  const [target, setTarget] = useState(EVERYONE_ROLE);
  const current = overrides.find((override) => override.target === target);
  const settingsOf = (): Record<string, Setting> => Object.fromEntries(
    CHANNEL_GROUPS.flatMap((group) => group.keys).map((item) => [item.key, current?.allow.includes(item.key) ? "allow" : current?.deny.includes(item.key) ? "deny" : "inherit"]),
  );
  const [draft, setDraft] = useState<Record<string, Setting>>(settingsOf);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  useEffect(() => {
    setError("");
    setSaved(false);
  }, [target]);
  // The override as the server has it, for the role picked; also after saving, when it comes back.
  useLayoutEffect(() => setDraft(settingsOf()), [target, JSON.stringify(current ?? null)]);
  // The channel was deleted, or this person can no longer see it.
  useEffect(() => {
    if (!state.channels.some((item) => item.id === channel.id)) onClose();
  }, [state.channels]);

  // A text channel has no voice to allow or deny.
  const groups = CHANNEL_GROUPS.filter((group) => channel.kind === "voice" || group.label !== "Voice");
  const original = settingsOf();
  const dirty = Object.keys(draft).some((key) => draft[key] !== original[key]);
  const targetName = (id: string) => (id === EVERYONE_ROLE ? "@everyone" : state.roles.find((role) => role.id === id)?.name ?? id);

  async function save() {
    setBusy(true);
    setError("");
    const allow = Object.keys(draft).filter((key) => draft[key] === "allow");
    const deny = Object.keys(draft).filter((key) => draft[key] === "deny");
    try {
      await voice.setChannelPermissions(channel.id, target, allow, deny);
      setSaved(true);
    } catch (failure) {
      setError(errorMessage(failure));
    }
    setBusy(false);
  }

  return (
    <Dialog
      title={`Permissions: #${channel.name}`}
      onClose={onClose}
      footer={(
        <>
          {saved && !dirty && <small class="vperms__saved" role="status"><Icon name="check" size={16} />Saved</small>}
          <button type="button" class="button button--ghost" onClick={onClose}>Close</button>
          <button type="button" class="button button--ghost" disabled={busy || !dirty} onClick={() => setDraft(original)}>Reset</button>
          <button type="submit" form="vperms-form" class="button button--primary" disabled={busy || !dirty}>Save</button>
        </>
      )}
    >
      <div class="vroles vperms">
        <div class="vroles__side">
          <ul class="vroles__list" aria-label="Roles">
            {targets.map((role) => {
              const set = overrides.some((override) => override.target === role.id);
              return (
                <li key={role.id} class={`vroles__item${role.id === target ? " is-selected" : ""}`}>
                  <button type="button" class="vroles__pick" aria-current={role.id === target ? "true" : undefined} onClick={() => setTarget(role.id)}>
                    <RoleDot colour={role.colour} />
                    <span class="vroles__name">{targetName(role.id)}</span>
                    {set && <span class="vperms__set" title="Has permissions set in this channel" aria-label="set here" />}
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
        <form id="vperms-form" class="vroles__edit voice-form" aria-label={`Permissions for ${targetName(target)}`} onSubmit={(event) => { event.preventDefault(); void save(); }}>
          <p class="vroles__note">
            <Icon name="info" size={16} />
            {target === EVERYONE_ROLE
              ? "What everyone can do here. Roles' settings below go on top of this."
              : `What ${targetName(target)} can do here, over @everyone's settings. Inherit uses the role's server permissions.`}
          </p>
          {groups.map((group) => (
            <fieldset class="vsettings__group" key={group.label}>
              <legend>{group.label}</legend>
              {group.keys.map((item) => (
                <div class="vperms__row" key={item.key}>
                  <span class="vroles__perm-text"><span>{item.label}</span><small>{item.hint}</small></span>
                  <div class="vperms__tri" role="radiogroup" aria-label={item.label}>
                    {SETTINGS.map((setting) => (
                      <label key={setting.id} class={`vperms__opt is-${setting.id}${draft[item.key] === setting.id ? " is-active" : ""}`} title={setting.label}>
                        <input
                          type="radio"
                          name={`vperm-${item.key}`}
                          aria-label={setting.label}
                          checked={draft[item.key] === setting.id}
                          disabled={busy}
                          onChange={() => setDraft({ ...draft, [item.key]: setting.id })}
                        />
                        <Icon name={setting.icon} size={16} />
                      </label>
                    ))}
                  </div>
                </div>
              ))}
            </fieldset>
          ))}
          {error && <div class="alert alert--danger" role="alert">{error}</div>}
        </form>
      </div>
    </Dialog>
  );
}
