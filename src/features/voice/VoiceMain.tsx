import { ConfirmDialog } from "../../components/confirm";
import { EmptyState, Icon, Spinner } from "../../components/ui";
import { addressOf } from "../../services/voice/bookmarks";
import { serverLabel } from "../../services/voice/client";
import { BansDialog } from "./BansDialog";
import { ChannelPane } from "./ChannelPane";
import { ChannelPermissionsDialog } from "./ChannelPermissions";
import { ClientInfoDialog } from "./ClientInfo";
import { ConnectDialog } from "./Connections";
import { ChannelDialog, TextDialog, VolumeDialog } from "./dialogs";
import { FilesDialog } from "./FilesDialog";
import { MemberRolesDialog, RolesDialog } from "./RolesDialog";
import type { VoiceUi } from "./useVoiceUi";
import { serverInitials, serverName } from "./util";

/** Voice mode's main area: the selected channel's text, or a way to connect. */
export function VoiceMain({ ui }: { ui: VoiceUi }) {
  const { voice, state, viewed, here, shown } = ui;
  const connected = here && state.phase === "connected" && Boolean(state.me);
  const elsewhere = state.phase !== "idle" && !here;

  let body;
  if (!viewed) {
    body = (
      <section class="thread thread--empty">
        <EmptyState icon="lan" title="No voice server yet" sub="Connect to a self-hosted voice server by its address to talk, chat and share your screen." />
        <button type="button" class="button button--primary" onClick={() => ui.connect()}><Icon name="add" size={18} />Connect to a server</button>
      </section>
    );
  } else if (!here) {
    body = (
      <section class="thread thread--empty" aria-label={serverName(viewed)}>
        <div class="vconnect">
          <span class="vtile vtile--lg">{serverInitials(serverName(viewed))}</span>
          <span class="vconnect__text"><strong>{serverName(viewed)}</strong><small>{addressOf(viewed)}</small></span>
          {elsewhere && <p>You can be on one server at a time. Connecting here leaves <strong>{serverLabel(state)}</strong>.</p>}
          <button type="button" class="button button--primary button--block" onClick={() => ui.connect(viewed)}><Icon name="link" size={18} />Connect</button>
        </div>
      </section>
    );
  } else if (!connected) {
    body = (
      <section class="thread thread--empty">
        <Spinner label={state.phase === "reconnecting" ? `Reconnecting to ${serverLabel(state)}` : `Connecting to ${serverLabel(state)}`} />
        <button type="button" class="button button--ghost" onClick={() => void voice.disconnect()}>Cancel</button>
      </section>
    );
  } else {
    body = (
      <section class="pane voice" aria-label={serverLabel(state)}>
        {shown ? (
          <ChannelPane
            key={shown.id}
            voice={voice}
            state={state}
            channel={shown}
            draft={ui.drafts.get(shown.id) ?? ""}
            onDraft={(text) => ui.drafts.set(shown.id, text)}
            onJoin={() => ui.join(shown)}
            onConfirm={ui.setConfirm}
          />
        ) : (
          <div class="voice__main"><EmptyState icon="volume_up" title="No channels yet" sub="An admin can create the first one." /></div>
        )}
      </section>
    );
  }

  const close = () => ui.setAsk(null);
  return (
    <>
      {body}
      {ui.ask?.kind === "text" && <TextDialog ask={ui.ask} onClose={close} />}
      {ui.ask?.kind === "channel" && <ChannelDialog voice={voice} state={state} channel={ui.ask.channel} onClose={close} />}
      {ui.ask?.kind === "category" && <ChannelDialog voice={voice} state={state} category={ui.ask.category} onClose={close} />}
      {ui.ask?.kind === "newChannel" && (
        <ChannelDialog
          voice={voice}
          state={state}
          kind={ui.ask.channelKind}
          categoryId={ui.ask.categoryId}
          onClose={close}
          onCreated={(channel) => { if (channel.kind === "text") ui.select(channel.id); }}
        />
      )}
      {ui.ask?.kind === "volume" && <VolumeDialog member={ui.ask.member} onClose={close} />}
      {ui.ask?.kind === "info" && <ClientInfoDialog voice={voice} state={state} member={ui.ask.member} onConfirm={ui.setConfirm} onClose={close} />}
      {ui.ask?.kind === "files" && <FilesDialog voice={voice} state={state} channelId={ui.ask.channelId} onConfirm={ui.setConfirm} onClose={close} />}
      {ui.ask?.kind === "roles" && <RolesDialog voice={voice} state={state} onConfirm={ui.setConfirm} onClose={close} />}
      {ui.ask?.kind === "memberRoles" && <MemberRolesDialog voice={voice} state={state} member={ui.ask.member} onClose={close} />}
      {ui.ask?.kind === "permissions" && <ChannelPermissionsDialog voice={voice} state={state} channel={ui.ask.channel} onClose={close} />}
      {ui.ask?.kind === "bans" && <BansDialog voice={voice} state={state} onConfirm={ui.setConfirm} onClose={close} />}
      {ui.confirm && <ConfirmDialog confirm={ui.confirm} onClose={() => ui.setConfirm(null)} />}
      {ui.connecting && (
        <ConnectDialog voice={voice} bookmark={ui.connecting.bookmark} onClose={ui.closeConnect} onConnected={ui.closeConnect} />
      )}
    </>
  );
}
