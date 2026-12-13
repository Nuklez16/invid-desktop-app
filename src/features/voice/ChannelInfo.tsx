import { useEffect, useMemo, useState } from "preact/hooks";
import { loadImage, openExternal } from "../../app/native";
import { Icon, IconButton } from "../../components/ui";
import { SHARE_FRAME_RATES, SHARE_HEIGHTS } from "../../services/voice/captureWire";
import { hasFeature, serverLabel, type VoiceClient, type VoiceState } from "../../services/voice/client";
import { parseLinks } from "../../services/voice/links";
import { DESCRIPTION_MAX, type Channel } from "../../services/voice/types";

/** The best a share can be, from what the screen share popover offers. */
const SHARE_BEST = `Up to ${Math.max(...SHARE_HEIGHTS)}p at ${Math.max(...SHARE_FRAME_RATES)} fps`;
/** At most this many pictures are offered, whatever the server sends. */
const IMAGES_MAX = 8;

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
  const limit = hasFeature(state, "channel.limit") ? channel.userLimit ?? 0 : 0;
  const occupancy = limit > 0 ? `${people} of ${limit} people in this channel` : `${people} ${people === 1 ? "person" : "people"} in this channel`;
  const rows: [string, string][] = voiced
    ? [
      ["Screen sharing", channel.screenshare ? SHARE_BEST : "Off"],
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

/**
 * Text as text nodes, with web links clickable and pictures under it. A
 * modified server could send any amount, so it is cut to what servers allow.
 */
function Description({ text }: { text: string }) {
  const { segments, images } = useMemo(() => {
    const parsed = parseLinks(text.slice(0, DESCRIPTION_MAX));
    return { segments: parsed.segments, images: parsed.images.slice(0, IMAGES_MAX) };
  }, [text]);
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
 * it loads only once the viewer asks to see it. The desktop app fetches it
 * (the page may load no web images) and it shows from a blob: URL; the
 * browser preview the tests use loads the address itself.
 */
function RemoteImage({ url }: { url: string }) {
  const [shown, setShown] = useState(false);
  const [failed, setFailed] = useState(false);
  const [src, setSrc] = useState<string | null>(null);
  const host = new URL(url).host;

  useEffect(() => {
    if (!shown) return;
    let live = true;
    let objectUrl: string | null = null;
    loadImage(url).then((blob) => {
      if (!live) return;
      if (!blob) return setSrc(url);
      objectUrl = URL.createObjectURL(blob);
      setSrc(objectUrl);
    }, () => live && setFailed(true));
    return () => {
      live = false;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [shown, url]);

  if (!shown) {
    return (
      <button type="button" class="vinfo__reveal" title={url} onClick={() => setShown(true)}>
        <Icon name="image" size={18} />
        <span>Show image<small>{host} will see that you viewed it.</small></span>
      </button>
    );
  }
  if (failed) return <p class="vinfo__broken"><Icon name="broken_image" size={16} />The image from {host} couldn't be loaded.</p>;
  if (!src) return null;
  return (
    <a class="vinfo__image" href={url} title={`Open the image from ${host}`} rel="noopener noreferrer" onClick={(event) => open(event, url)} onAuxClick={(event) => event.preventDefault()}>
      <img src={src} alt={`Image from ${host}`} referrerpolicy="no-referrer" loading="lazy" draggable={false} onError={() => setFailed(true)} />
    </a>
  );
}
