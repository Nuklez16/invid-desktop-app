import { useMemo, useState } from "preact/hooks";
import { openExternal } from "../../app/native";
import { Icon, IconButton } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { parseLinks } from "../../services/voice/links";
import { hasFeature, serverLabel } from "../../services/voice/state";
import type { Channel } from "../../services/voice/types";

/**
 * Channel info, beside the chat: what the channel is, its voice settings and
 * who fits in it, and its description with links and pictures.
 */
export function ChannelInfo({ voice, state, channel, label, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  /** "#general" for text, the plain name for voice. */
  label: string;
  onClose: () => void;
}) {
  const voiced = channel.kind === "voice";
  const people = state.members.filter((member) => member.channelId === channel.id).length;
  const limit = channel.userLimit ?? 0;
  const occupancy = limit > 0 ? `${people} of ${limit} people in this channel` : `${people} ${people === 1 ? "person" : "people"} in this channel`;
  const rows: [string, string][] = voiced
    ? [
      ["Screen sharing", channel.screenshare ? "Up to 1080p" : "Off"],
      ["Access", voice.canIn(channel.id, "voice.connect") ? "Open" : "Locked"],
      ["Encryption", "End-to-end"],
      ...(channel.isDefault ? [["Default channel", "Yes"] as [string, string]] : []),
    ]
    : [["Encryption", "End-to-end"]];
  // Servers from before descriptions had only the topic.
  const description = hasFeature(state, "channel.description") ? channel.description ?? "" : channel.topic;

  return (
    <aside class="details vinfo" aria-label="Channel info">
      <div class="details__head">
        <h2>Channel info</h2>
        <IconButton icon="close" label="Close channel info" size="md" onClick={onClose} />
      </div>
      <div class="details__scroll">
        <section class="vinfo__about">
          <span class="vinfo__tile"><Icon name={voiced ? "volume_up" : "tag"} size={24} /></span>
          <h3>{label}</h3>
          <small>{voiced ? "Voice channel" : "Text channel"} · {serverLabel(state)}</small>
          {voiced && (
            <span class="vinfo__facts">
              <span title="Codec"><Icon name="graphic_eq" size={15} />{Math.round(channel.bitrate / 1000)} kbps Opus</span>
              <span role="img" aria-label={occupancy} title={occupancy}><Icon name="group" size={15} />{limit > 0 ? `${people}/${limit}` : people}</span>
            </span>
          )}
        </section>
        <section class="vinfo__details">
          <div class="details__label"><span class="overline">Details</span></div>
          {rows.map(([name, value]) => (
            <div class="vinfo__row" key={name}><span>{name}</span><strong>{value}</strong></div>
          ))}
        </section>
        <section class="vinfo__desc">
          <div class="details__label"><span class="overline" id="vinfo-desc-label">Description</span></div>
          <div class="vinfo__text" tabIndex={0} role="region" aria-labelledby="vinfo-desc-label">
            {description.trim() ? <Description text={description} /> : <p class="is-empty">No description set.</p>}
          </div>
        </section>
      </div>
    </aside>
  );
}

/** Text as text nodes, with web links clickable and pictures under it. */
function Description({ text }: { text: string }) {
  const { segments, images } = useMemo(() => parseLinks(text), [text]);
  return (
    <>
      <p>
        {segments.map((part, index) => part.kind === "text" ? part.text : (
          <a key={index} href={part.url} title={part.url} rel="noopener noreferrer" onClick={(event) => open(event, part.url)} onAuxClick={(event) => event.preventDefault()}>
            {part.text}
          </a>
        ))}
      </p>
      {images.map((url) => <RemoteImage key={url} url={url} />)}
    </>
  );
}

/** Links open in the browser; the window itself never navigates. */
function open(event: MouseEvent, url: string) {
  event.preventDefault();
  openExternal(url);
}

/**
 * A picture from the description. The site it is on sees who looks at it, so
 * it loads only once the viewer asks to see it.
 */
function RemoteImage({ url }: { url: string }) {
  const [shown, setShown] = useState(false);
  const [failed, setFailed] = useState(false);
  const host = new URL(url).host;
  if (!shown) {
    return (
      <button type="button" class="vinfo__reveal" title={url} onClick={() => setShown(true)}>
        <Icon name="image" size={18} />
        <span>Show image<small>{host} will see that you viewed it.</small></span>
      </button>
    );
  }
  if (failed) return <p class="vinfo__broken"><Icon name="broken_image" size={16} />The image from {host} couldn't be loaded.</p>;
  return (
    <a class="vinfo__image" href={url} title={`Open the image from ${host}`} rel="noopener noreferrer" onClick={(event) => open(event, url)} onAuxClick={(event) => event.preventDefault()}>
      <img src={url} alt={`Image from ${host}`} referrerpolicy="no-referrer" loading="lazy" draggable={false} onError={() => setFailed(true)} />
    </a>
  );
}
