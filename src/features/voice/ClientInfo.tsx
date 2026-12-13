import { useEffect, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { Dialog, errorMessage, Icon, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { rolesOf, untilLabel } from "../../services/voice/permissions";
import type { Member, MemberInfo } from "../../services/voice/types";
import type { ComponentChildren } from "preact";
import { RoleDot } from "./RolesDialog";
import { duration, formatBytes, percent } from "./util";

/** How often client info is asked for again while it is open. */
const INFO_EVERY_MS = 1_000;

/**
 * A connected person's details, kept current while open. The connection
 * figures come from their own app, a couple of seconds behind.
 */
export function ClientInfoDialog({ voice, state, member, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  member: Member;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const [info, setInfo] = useState<MemberInfo | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let current = true;
    const load = () => voice.memberInfo(member.id).then(
      (loaded) => { if (current) { setInfo(loaded); setError(""); } },
      (failure) => { if (current) setError(errorMessage(failure)); },
    );
    void load();
    const timer = window.setInterval(() => void load(), INFO_EVERY_MS);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [member.id]);

  const channel = state.channels.find((item) => item.id === info?.channelId);
  const stats = info?.stats;
  const none = "Not in a channel";
  // Presence is current; member.info is asked for every second.
  const live = state.members.find((item) => item.id === member.id) ?? member;
  const roles = rolesOf(state.roles, { roles: live.roles, admin: info?.admin ?? live.admin });
  const devices = info?.devices ?? live.devices ?? 1;
  const timeout = typeof live.timeoutUntil === "number" && live.timeoutUntil > Date.now() ? live.timeoutUntil : null;
  const rows: [string, ComponentChildren][] = info ? [
    ["Username", info.username],
    ["Roles", roles.length ? (
      <span class="vinfo__roles">
        {roles.map((role) => <span class="vrole-badge" key={role.id} style={role.colour ? { borderColor: role.colour } : undefined}><RoleDot colour={role.colour} />{role.name}</span>)}
      </span>
    ) : "None"],
    ...(timeout ? [["Timed out", `Until ${untilLabel(timeout)}`] as [string, ComponentChildren]] : []),
    ["Devices", devices > 1 ? `Connected on ${devices} devices` : "Connected on 1 device"],
    ["Channel", channel?.name ?? (info.channelId ? "A channel you can't see" : "None")],
    ["Connected for", duration(info.connectedMs)],
    ["Idle for", duration(info.idleMs)],
    ["Ping", info.ping === null ? "Measuring…" : `${info.ping} ms`],
    ["Packet loss", stats ? `${percent(stats.lossSent)} sent · ${percent(stats.lossReceived)} received` : none],
    ["Bytes sent", stats ? formatBytes(stats.bytesSent) : none],
    ["Bytes received", stats ? formatBytes(stats.bytesReceived) : none],
    ["Bandwidth, last second", stats ? `${formatBytes(stats.rateSent)}/s sent · ${formatBytes(stats.rateReceived)}/s received` : none],
    ["Voice codec", stats ? (stats.voiceBitrate ? `Opus, up to ${Math.round(stats.voiceBitrate / 1000)} kbps` : "Opus, microphone closed") : none],
  ] : [];

  return (
    <Dialog title={`Client info: ${member.username}`} onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Close</button>}>
      {error && <div class="alert alert--danger" role="alert">{error}</div>}
      {!info && !error && <Spinner label="Loading client info" />}
      {info && (
        <dl class="vinfo">
          {rows.map(([label, value]) => (
            <div key={label}><dt>{label}</dt><dd>{value}</dd></div>
          ))}
        </dl>
      )}
      <SecurityCode voice={voice} state={state} member={member} />
      {member.id === state.me?.id && <OwnDevices voice={voice} state={state} onConfirm={onConfirm} />}
    </Dialog>
  );
}

const deviceDate = (at: number) => new Date(at).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "numeric", minute: "2-digit" });

/**
 * This person's devices on the server, each a holder of their keys. One
 * no longer used can be removed so it gets no later keys; the server also
 * removes devices unseen for 90 days.
 */
export function OwnDevices({ voice, state, onConfirm }: { voice: VoiceClient; state: VoiceState; onConfirm: (confirm: Confirm) => void }) {
  const devices = state.myDevices;
  return (
    <section class="vcode" aria-label="Your devices on this server">
      <h3 class="vcode__title"><Icon name="devices" size={16} />Your devices on this server</h3>
      {devices.length === 0 ? <p class="muted">None registered yet.</p> : (
        <dl class="vinfo vdevices">
          {devices.map((device) => (
            <div key={device.deviceId} data-device={device.deviceId}>
              <dt>Added {deviceDate(device.createdAt)}</dt>
              <dd>
                {device.current ? <span class="vdevices__here">This computer</span> : (
                  <button
                    type="button"
                    class="button button--ghost button--sm"
                    onClick={() => onConfirm({
                      title: "Remove device",
                      body: `Remove the device added ${deviceDate(device.createdAt)}? It won't get keys for new messages or voice on this server. If it connects again it is added back as a new device.`,
                      label: "Remove",
                      run: () => voice.removeDevice(device.deviceId),
                    })}
                  >Remove</button>
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      <small class="vcode__hint">Devices unseen for 90 days are removed by the server.</small>
    </section>
  );
}

/**
 * A person's security code: a digest of their devices' public keys, which two
 * people compare to know nobody slipped a device in between them.
 */
export function SecurityCode({ voice, state, member }: { voice: VoiceClient; state: VoiceState; member: Pick<Member, "id" | "username"> }) {
  const self = member.id === state.me?.id;
  const [code, setCode] = useState<string | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const trust = voice.deviceTrust(member.id);
  const changed = trust === "changed" || state.keysChanged.includes(member.id);
  useEffect(() => {
    let current = true;
    setCode(undefined);
    voice.securityCode(member.id).then((made) => { if (current) setCode(made); }, () => { if (current) setCode(null); });
    return () => { current = false; };
  }, [voice, member.id, state.myDevices, state.keysChanged]);
  async function confirmCode() {
    if (!code || busy) return;
    setBusy(true);
    setError("");
    try {
      await voice.confirmCode(member.id, code);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }
  const groups = code ? code.split(" ") : [];
  return (
    <section class="vcode" aria-label={self ? "Your security code" : `${member.username}'s security code`}>
      <h3 class="vcode__title"><Icon name="lock" size={16} />{self ? "Your security code" : "Security code"}</h3>
      {changed && (
        <div class="alert vcode__changed" role="alert"><Icon name="warning" size={16} />{member.username}'s security keys changed since you last saw them.</div>
      )}
      {code === undefined && <Spinner label="Working out the security code" />}
      {code === null && <p class="muted">No security keys yet: {self ? "this device hasn't registered" : `${member.username} hasn't connected with encryption`}.</p>}
      {code && (
        <p class="vcode__digits" aria-label={code}>
          {groups.map((group, index) => <span key={index}>{group}</span>)}
        </p>
      )}
      <small class="vcode__hint">
        {self
          ? "Check your device list and compare this code with another trusted device before confirming."
          : `Compare this code with ${member.username} over a separate trusted channel before confirming.`}
      </small>
      {trust === "changed" && <p class="alert" role="alert">Device keys changed. Confirm the new code before using these devices for encrypted conversations.</p>}
      {error && <p class="alert" role="alert">{error}</p>}
      {trust === "verified" ? <p class="muted">Security code verified</p> : code && (
        <button class="button button--sm" type="button" disabled={busy} onClick={confirmCode}>I compared the code and it matches</button>
      )}
    </section>
  );
}
