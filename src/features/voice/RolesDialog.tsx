// Server settings → Roles (role.manage), and a person's roles from their
// right-click menu. The server enforces rank; these only disable what it
// would refuse: roles at or above your highest, and permissions you don't hold.

import { useEffect, useLayoutEffect, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { Dialog, errorMessage, Icon } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import {
  ADMIN_ROLE, canGrant, canTouchRole, CHANNEL_GROUPS, EVERYONE_ROLE, has, isAdmin, SERVER_GROUPS,
} from "../../services/voice/permissions";
import type { Member, Role } from "../../services/voice/types";
import { knownAsMember } from "../../services/voice/userList";
import { act } from "./util";

/** Colours offered as swatches; any other can be picked with the colour field. */
export const ROLE_SWATCHES: { name: string; colour: string }[] = [
  { name: "Red", colour: "#e5484d" },
  { name: "Orange", colour: "#f76b15" },
  { name: "Yellow", colour: "#ffc53d" },
  { name: "Green", colour: "#46a758" },
  { name: "Teal", colour: "#12a594" },
  { name: "Blue", colour: "#3e63dd" },
  { name: "Purple", colour: "#8e4ec6" },
  { name: "Pink", colour: "#d6409f" },
];

interface Draft {
  name: string;
  colour: string | null;
  mentionable: boolean;
  hoist: boolean;
  permissions: string[];
}

const draftOf = (role: Role): Draft => ({ name: role.name, colour: role.colour, mentionable: role.mentionable, hoist: role.hoist, permissions: [...role.permissions] });
const sameSet = (a: string[], b: string[]) => a.length === b.length && a.every((item) => b.includes(item));

/** An icon button that can be disabled. */
export function SmallButton({ icon, label, disabled, onClick }: { icon: string; label: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button type="button" class="icon-button icon-button--sm" aria-label={label} title={label} disabled={disabled} onClick={onClick}>
      <Icon name={icon} size={16} />
    </button>
  );
}

/** The role's dot in its colour, or an outline for none. */
export function RoleDot({ colour }: { colour: string | null | undefined }) {
  return <span class={`vrole-dot${colour ? "" : " is-none"}`} style={colour ? { background: colour } : undefined} aria-hidden="true" />;
}

export function RolesDialog({ voice, state, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  // Top first, as the member list ranks them.
  const roles = [...state.roles].sort((a, b) => b.position - a.position);
  const [selectedId, setSelectedId] = useState<string>(() => roles.find((role) => role.id !== ADMIN_ROLE && role.id !== EVERYONE_ROLE && canTouchRole(state, role))?.id ?? EVERYONE_ROLE);
  const role = roles.find((item) => item.id === selectedId) ?? roles.find((item) => item.id === EVERYONE_ROLE);
  const [draft, setDraft] = useState<Draft | null>(role ? draftOf(role) : null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  // A new role picked: start from it. Edits in progress stay while the server sends others' changes.
  useLayoutEffect(() => {
    setDraft(role ? draftOf(role) : null);
    setError("");
  }, [role?.id]);
  // The role went (deleted here or by someone else): back to everyone.
  useEffect(() => {
    if (!roles.some((item) => item.id === selectedId)) setSelectedId(EVERYONE_ROLE);
  }, [state.roles]);

  // Reordering works on every role but everyone and Admin, bottom to top.
  const movable = [...state.roles].filter((item) => item.id !== EVERYONE_ROLE && item.id !== ADMIN_ROLE).sort((a, b) => a.position - b.position);
  const move = (item: Role, by: 1 | -1) => {
    const ids = movable.map((entry) => entry.id);
    const from = ids.indexOf(item.id);
    const to = from + by;
    if (from < 0 || to < 0 || to >= ids.length) return;
    [ids[from], ids[to]] = [ids[to], ids[from]];
    act("Couldn't move the role", voice.reorderRoles(ids));
  };
  const canMove = (item: Role, by: 1 | -1) => {
    const index = movable.findIndex((entry) => entry.id === item.id);
    const other = movable[index + by];
    return index >= 0 && Boolean(other) && canTouchRole(state, item) && canTouchRole(state, other);
  };

  async function create() {
    setBusy(true);
    setError("");
    try {
      const { role: made } = await voice.createRole({ name: "New role" });
      setSelectedId(made.id);
    } catch (failure) {
      setError(errorMessage(failure));
    }
    setBusy(false);
  }

  const touchable = role ? canTouchRole(state, role) : false;
  const everyone = role?.id === EVERYONE_ROLE;
  const admin = role?.id === ADMIN_ROLE;
  const dirty = Boolean(role && draft && (draft.name.trim() !== role.name || draft.colour !== role.colour || draft.mentionable !== role.mentionable
    || draft.hoist !== role.hoist || !sameSet(draft.permissions, role.permissions)));

  async function save() {
    if (!role || !draft) return;
    setBusy(true);
    setError("");
    const change: Parameters<VoiceClient["updateRole"]>[1] = {};
    if (!everyone && draft.name.trim() !== role.name) change.name = draft.name.trim();
    if (draft.colour !== role.colour) change.colour = draft.colour;
    if (draft.mentionable !== role.mentionable) change.mentionable = draft.mentionable;
    if (draft.hoist !== role.hoist) change.hoist = draft.hoist;
    if (!admin && !sameSet(draft.permissions, role.permissions)) change.permissions = draft.permissions;
    try {
      const { role: saved } = await voice.updateRole(role.id, change);
      setDraft(draftOf(saved));
    } catch (failure) {
      setError(errorMessage(failure));
    }
    setBusy(false);
  }

  const toggle = (key: string, on: boolean) => draft && setDraft({ ...draft, permissions: on ? [...draft.permissions, key] : draft.permissions.filter((item) => item !== key) });
  const groups = [...SERVER_GROUPS, ...CHANNEL_GROUPS];

  return (
    <Dialog
      title="Roles"
      onClose={onClose}
      footer={<button type="button" class="button button--ghost" onClick={onClose}>Close</button>}
    >
      <div class="vroles">
        <div class="vroles__side">
          <button type="button" class="button button--sm vroles__create" disabled={busy} onClick={() => void create()}><Icon name="add" size={18} />Create role</button>
          <ul class="vroles__list" aria-label="Roles, highest first">
            {roles.map((item) => (
              <li key={item.id} class={`vroles__item${item.id === role?.id ? " is-selected" : ""}`}>
                <button
                  type="button"
                  class="vroles__pick"
                  aria-current={item.id === role?.id ? "true" : undefined}
                  onClick={() => setSelectedId(item.id)}
                >
                  <RoleDot colour={item.colour} />
                  <span class="vroles__name">{item.id === EVERYONE_ROLE ? "@everyone" : item.name}</span>
                  {!canTouchRole(state, item) && <Icon name="lock" size={14} class="vroles__locked" />}
                </button>
                {item.id !== EVERYONE_ROLE && item.id !== ADMIN_ROLE && (
                  <span class="vroles__moves">
                    <SmallButton icon="arrow_upward" label={`Move ${item.name} up`} disabled={!canMove(item, 1)} onClick={() => move(item, 1)} />
                    <SmallButton icon="arrow_downward" label={`Move ${item.name} down`} disabled={!canMove(item, -1)} onClick={() => move(item, -1)} />
                  </span>
                )}
              </li>
            ))}
          </ul>
        </div>

        {role && draft && (
          <form
            class="vroles__edit voice-form"
            aria-label={`Edit ${everyone ? "@everyone" : role.name}`}
            onSubmit={(event) => { event.preventDefault(); void save(); }}
          >
            {!touchable && (
              <p class="vroles__note"><Icon name="lock" size={16} />{admin
                ? "Only Admins can change the Admin role."
                : "This role is at or above your highest role, so you can't change it."}</p>
            )}
            <fieldset class="vroles__fields" disabled={!touchable || busy}>
              {!everyone && (
                <div class="field">
                  <label for="vrole-name">Role name</label>
                  <input id="vrole-name" class="input" required maxLength={32} value={draft.name} onInput={(event) => setDraft({ ...draft, name: event.currentTarget.value })} />
                </div>
              )}
              {!everyone && (
                <div class="field">
                  <label id="vrole-colour-label">Colour</label>
                  <div class="vroles__swatches" role="group" aria-labelledby="vrole-colour-label">
                    <button type="button" class={`vroles__swatch is-none${draft.colour === null ? " is-active" : ""}`} aria-label="No colour" aria-pressed={draft.colour === null} onClick={() => setDraft({ ...draft, colour: null })} />
                    {ROLE_SWATCHES.map((swatch) => (
                      <button
                        type="button"
                        key={swatch.colour}
                        class={`vroles__swatch${draft.colour === swatch.colour ? " is-active" : ""}`}
                        style={{ background: swatch.colour }}
                        aria-label={swatch.name}
                        aria-pressed={draft.colour === swatch.colour}
                        onClick={() => setDraft({ ...draft, colour: swatch.colour })}
                      />
                    ))}
                    <input type="color" class="vroles__custom" aria-label="Custom colour" value={draft.colour ?? "#99aab5"} onInput={(event) => setDraft({ ...draft, colour: event.currentTarget.value })} />
                  </div>
                </div>
              )}
              {!everyone && (
                <>
                  <label class="switch">
                    <input type="checkbox" role="switch" checked={draft.hoist} onChange={(event) => setDraft({ ...draft, hoist: event.currentTarget.checked })} />
                    <span class="switch__track" />
                    <span class="switch__text"><span>Show apart in the member list</span><small>People with this role are listed under its name.</small></span>
                  </label>
                  <label class="switch">
                    <input type="checkbox" role="switch" checked={draft.mentionable} onChange={(event) => setDraft({ ...draft, mentionable: event.currentTarget.checked })} />
                    <span class="switch__track" />
                    <span class="switch__text"><span>Anyone can @mention this role</span><small>Otherwise only people who can mention @everyone can.</small></span>
                  </label>
                </>
              )}
              {admin ? (
                <p class="muted">Admins can do everything on the server. The Admin role's permissions can't change.</p>
              ) : groups.map((group) => (
                <fieldset class="vsettings__group vroles__group" key={group.label}>
                  <legend>{group.label}</legend>
                  {group.keys.map((item) => {
                    const checked = has(draft.permissions, item.key);
                    // You can only grant what you hold; taking away is always allowed within rank.
                    const locked = !checked && !canGrant(state, item.key);
                    return (
                      <label class="check vroles__perm" key={item.key} title={locked ? "You can only give permissions you have yourself." : undefined}>
                        <input type="checkbox" checked={checked} disabled={locked} onChange={(event) => toggle(item.key, event.currentTarget.checked)} />
                        <span class="check__box"><Icon name="check" size={14} /></span>
                        <span class="vroles__perm-text"><span>{item.label}</span><small>{item.hint}</small></span>
                      </label>
                    );
                  })}
                </fieldset>
              ))}
            </fieldset>
            {error && <div class="alert alert--danger" role="alert">{error}</div>}
            {touchable && (
              <div class="vroles__actions">
                {!everyone && !admin && (
                  <button
                    type="button"
                    class="button button--ghost is-danger"
                    disabled={busy}
                    onClick={() => onConfirm({
                      title: "Delete role",
                      body: `Delete ${role.name}? Everyone who has it loses it, and its channel permissions go.`,
                      label: "Delete",
                      run: () => voice.deleteRole(role.id),
                    })}
                  ><Icon name="delete" size={18} />Delete role</button>
                )}
                <span class="vroles__spacer" />
                <button type="button" class="button button--ghost" disabled={!dirty || busy} onClick={() => setDraft(draftOf(role))}>Reset</button>
                <button type="submit" class="button button--primary" disabled={!dirty || busy || (!everyone && !draft.name.trim())}>Save changes</button>
              </div>
            )}
          </form>
        )}
      </div>
    </Dialog>
  );
}

/** A person's roles, each switched on or off at once. */
export function MemberRolesDialog({ voice, state, member: initial, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  member: Member;
  onClose: () => void;
}) {
  // The list follows the server: someone else may change their roles meanwhile.
  // Someone offline (from the Members panel) follows the known list instead.
  const known = state.knownMembers?.find((item) => item.userId === initial.id);
  const member = state.members.find((item) => item.id === initial.id) ?? (known ? knownAsMember(known) : initial);
  const held = new Set(member.roles ?? []);
  if (member.admin) held.add(ADMIN_ROLE);
  const roles = [...state.roles].filter((role) => role.id !== EVERYONE_ROLE).sort((a, b) => b.position - a.position);
  const [error, setError] = useState("");
  const set = async (role: Role, on: boolean) => {
    setError("");
    const next = new Set(member.roles ?? []);
    if (on) next.add(role.id);
    else next.delete(role.id);
    try {
      if (role.id === ADMIN_ROLE) await voice.setAdmin(member.id, on);
      else await voice.setMemberRoles(member.id, [...next]);
    } catch (failure) {
      setError(errorMessage(failure));
    }
  };
  return (
    <Dialog title={`Roles: ${member.username}`} onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Done</button>}>
      <div class="voice-form">
        {roles.length <= 1 && <p class="muted">There are no roles to give yet. Create them under Roles, in the server switcher.</p>}
        <ul class="vroles__checks" aria-label={`${member.username}'s roles`}>
          {roles.map((role) => {
            const locked = role.id === ADMIN_ROLE ? !isAdmin(state) : !canTouchRole(state, role);
            return (
              <li key={role.id}>
                <label class="check vroles__perm" title={locked ? "This role is at or above your highest role." : undefined}>
                  <input type="checkbox" checked={held.has(role.id)} disabled={locked} onChange={(event) => void set(role, event.currentTarget.checked)} />
                  <span class="check__box"><Icon name="check" size={14} /></span>
                  <RoleDot colour={role.colour} />
                  <span>{role.name}</span>
                </label>
              </li>
            );
          })}
        </ul>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </div>
    </Dialog>
  );
}
