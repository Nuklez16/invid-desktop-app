import { useEffect, useRef, useState } from "preact/hooks";
import { toast, toastError } from "../../components/toast";
import { Icon, IconButton, Spinner, Switch, useDismiss } from "../../components/ui";
import { canCaptureNatively, listCaptureSources, type CaptureSource, type SoundApp } from "../../services/voice/capture";
import { SHARE_FRAME_RATES, SHARE_HEIGHTS, shareSummary, type ShareSettings } from "../../services/voice/captureWire";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { loadVoicePrefs } from "../../services/voice/prefs";
import { onLinux } from "../../app/platform.ts";

/** How often the thumbnails are taken again while the picker is open. */
const REFRESH_MS = 3000;
/** The same while a share runs: taking every window's picture competes with the capture. */
const LIVE_REFRESH_MS = 10_000;

type Kind = CaptureSource["kind"];

interface Tile extends CaptureSource {
  /** The thumbnail as an object URL. */
  picture: string | null;
}

/**
 * The screen share popover above the voice bar. Before sharing it picks a
 * screen or window and how to share it; while sharing it shows what is sent,
 * and can switch the source or stop. Where the app can't list sources itself
 * it offers only the quality, and the system's picker asks what to share. On
 * Linux the desktop always asks, and the sound comes from an app picked here.
 */
export function ScreenShareMenu({ voice, state, onClose, anchor }: {
  voice: VoiceClient;
  state: VoiceState;
  onClose: () => void;
  /** The button that opens the popover's menu, so clicking it is not an outside click. */
  anchor: { current: Element | null };
}) {
  const box = useRef<HTMLDivElement>(null);
  useDismiss(true, onClose, box, anchor);
  const sharing = Boolean(state.share);
  const [view, setView] = useState<"pick" | "live">(sharing ? "live" : "pick");
  const [settings, setSettings] = useState<ShareSettings>(() => {
    const prefs = loadVoicePrefs();
    return { height: prefs.shareHeight, fps: prefs.shareFps, audio: prefs.shareAudio };
  });
  const [native] = useState(canCaptureNatively);
  // Linux: the desktop's picker asks what to share; the app lists only the sound.
  const portal = native && onLinux;
  const [soundFrom, setSoundFrom] = useState<string | null>(null);
  const sources = useSources(native && view === "pick", sharing ? LIVE_REFRESH_MS : REFRESH_MS);
  const [kind, setKind] = useState<Kind>("screen");
  const [picked, setPicked] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // A share that ends (by itself, or by the system's own button) leaves the live view.
  useEffect(() => {
    if (!sharing && view === "live") setView("pick");
  }, [sharing]);

  useEffect(() => {
    box.current?.querySelector<HTMLElement>("[data-autofocus], button:not(:disabled)")?.focus();
  }, [view]);

  // Listing failed: the system picker it is, as without native capture.
  const picking = native && !sources.failed && !portal;
  const shown = sources.list?.sources.filter((source) => source.kind === kind) ?? [];
  // A picked source that went away (closed, minimised) is not swapped for another: nothing is chosen.
  const chosen = picked === null ? shown[0] : shown.find((source) => source.id === picked);
  const audioAvailable = !picking || Boolean(sources.list?.audio);
  const share = state.share;
  const apps = sources.list?.apps ?? [];
  // An app that stopped playing is not swapped for another.
  const soundApp = apps.find((app) => app.id === soundFrom) ?? null;

  const go = async () => {
    if (picking && !chosen) return;
    setBusy(true);
    try {
      const audio = portal ? soundApp !== null : settings.audio && audioAvailable;
      const shared = await voice.startShare({ ...settings, audio, source: picking ? chosen ?? null : null, soundFrom: soundApp?.id ?? null });
      // The system can turn the sound down while the picture goes ahead.
      if (shared && audio && !shared.audio) {
        toast(
          "Sharing without sound",
          portal
            ? `Invid couldn't capture ${soundApp?.name ?? "that app"}'s sound. The picture is being shared.`
            : "Windows didn't let Invid capture the sound. The picture is being shared.",
        );
      }
      if (shared) onClose();
    } catch (failure) {
      toastError(sharing ? "Couldn't switch source" : "Couldn't share your screen", failure);
    } finally {
      setBusy(false);
    }
  };

  const changeSource = () => {
    if (share) setSettings({ height: share.height, fps: share.fps, audio: share.audio || settings.audio });
    setView("pick");
  };

  const heading = view === "live" ? "You're sharing" : sharing ? "Change source" : "Share your screen";

  return (
    <div ref={box} class="popover vshare" role="dialog" aria-label={heading}>
      <div class="vshare__head">
        <strong>{heading}</strong>
        <IconButton icon="close" label="Close" iconSize={18} onClick={onClose} />
      </div>

      {view === "live" && share ? (
        <>
          <div class="vshare__body">
            <LivePreview voice={voice} />
            <span class="vshare__current">
              <strong>{share.name}</strong>
              <small>{shareSummary(share)}</small>
            </span>
          </div>
          <div class="vshare__foot">
            <button type="button" class="button button--sm" onClick={changeSource}>Change source</button>
            <button
              type="button"
              class="button button--sm is-danger"
              onClick={() => {
                onClose();
                void voice.stopShare().catch((failure) => toastError("Couldn't stop sharing", failure));
              }}
            >
              <Icon name="cancel" size={16} />Stop sharing
            </button>
          </div>
        </>
      ) : (
        <>
          <div class="vshare__body">
            {picking ? (
              <>
                <Segmented
                  label="Source type"
                  options={[["screen", "Screens"], ["window", "Windows"]] as const}
                  value={kind}
                  onChange={(next) => {
                    setKind(next);
                    setPicked(null);
                  }}
                />
                <Sources tiles={shown} loading={!sources.list} kind={kind} chosen={chosen?.id ?? null} onPick={setPicked} />
                {sources.list && picked !== null && !chosen && (
                  <p class="vshare__note"><Icon name="info" size={16} />That {kind} is no longer available. Pick another.</p>
                )}
              </>
            ) : (
              <p class="vshare__note"><Icon name="info" size={16} />{portal ? "Your desktop will ask what to share." : "Your system will ask what to share."}</p>
            )}
            <div class="vshare__quality">
              <div class="vshare__option">
                <span class="overline">Resolution</span>
                <Segmented
                  label="Resolution"
                  options={SHARE_HEIGHTS.map((height) => [height, `${height}p`] as const)}
                  value={settings.height}
                  onChange={(height) => setSettings({ ...settings, height })}
                />
              </div>
              <div class="vshare__option">
                <span class="overline">Frame rate</span>
                <Segmented
                  label="Frame rate"
                  options={SHARE_FRAME_RATES.map((fps) => [fps, String(fps), `${fps} frames per second`] as const)}
                  value={settings.fps}
                  onChange={(fps) => setSettings({ ...settings, fps })}
                />
              </div>
            </div>
            {portal ? (
              <SoundFrom apps={apps} loading={!sources.list && !sources.failed} value={soundApp?.id ?? null} onChange={setSoundFrom} />
            ) : (
              <Switch
                checked={settings.audio && audioAvailable}
                disabled={!audioAvailable}
                label="Share audio"
                hint={audioAvailable ? undefined : "Needs Windows 10 version 2004 or later"}
                onChange={(audio) => setSettings({ ...settings, audio })}
              />
            )}
          </div>
          <div class="vshare__foot">
            <button type="button" class="button button--sm" onClick={() => (sharing ? setView("live") : onClose())}>Cancel</button>
            <button type="button" class="button button--sm button--primary" disabled={busy || (picking && !chosen)} onClick={() => void go()}>
              <Icon name="cast" size={16} />{sharing ? "Switch source" : "Go live"}
            </button>
          </div>
        </>
      )}
    </div>
  );
}

/**
 * Linux: which app's sound goes with the share. Only one app's, never
 * everything: everything includes the call, which would echo back to it.
 */
function SoundFrom({ apps, loading, value, onChange }: {
  apps: SoundApp[];
  loading: boolean;
  value: string | null;
  onChange: (id: string | null) => void;
}) {
  return (
    <div class="vshare__option">
      <label class="overline" for="vshare-sound">Share sound from</label>
      <select id="vshare-sound" class="input" value={value ?? ""} disabled={loading} onChange={(event) => onChange(event.currentTarget.value || null)}>
        <option value="">No sound</option>
        {apps.map((app) => <option key={app.id} value={app.id}>{app.name}</option>)}
      </select>
      <small class="vshare__hint">{apps.length ? "Only that app's sound is shared." : "Apps playing sound show up here."}</small>
    </div>
  );
}

/** A row of mutually exclusive buttons, each pressed or not. */
function Segmented<T extends string | number>({ label, options, value, onChange }: {
  label: string;
  /** Value, text, and an accessible name where the text is too terse. */
  options: readonly (readonly [T, string, string?])[];
  value: T;
  onChange: (value: T) => void;
}) {
  return (
    <div class="vsegmented" role="group" aria-label={label}>
      {options.map(([option, text, name]) => (
        <button type="button" key={option} aria-pressed={option === value} aria-label={name} onClick={() => onChange(option)}>{text}</button>
      ))}
    </div>
  );
}

/** The screens or windows to pick from, as a radio group of thumbnails. */
function Sources({ tiles, loading, kind, chosen, onPick }: {
  tiles: Tile[];
  loading: boolean;
  kind: Kind;
  chosen: string | null;
  onPick: (id: string) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  if (loading) return <div class="vshare__sources is-empty"><Spinner label="Finding screens and windows" /></div>;
  if (tiles.length === 0) {
    return <p class="vshare__sources is-empty">{kind === "screen" ? "No screens to share." : "No windows to share. Open the app you want to share first."}</p>;
  }
  // Arrow keys move the choice, as in any radio group.
  const onKey = (event: KeyboardEvent) => {
    const step = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const at = tiles.findIndex((tile) => tile.id === chosen);
    const next = at < 0 ? tiles[step > 0 ? 0 : tiles.length - 1] : tiles[(at + step + tiles.length) % tiles.length];
    onPick(next.id);
    list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(next.id)}"]`)?.focus();
  };
  return (
    <div ref={list} class="vshare__sources" role="radiogroup" aria-label={kind === "screen" ? "Screens" : "Windows"} onKeyDown={onKey}>
      {tiles.map((tile, index) => {
        const on = tile.id === chosen;
        // With nothing chosen, the first tile is where the keyboard enters the group.
        const reachable = on || (chosen === null && index === 0);
        return (
          <button
            type="button"
            key={tile.id}
            data-id={tile.id}
            class="vsource"
            role="radio"
            aria-checked={on}
            tabIndex={reachable ? 0 : -1}
            title={tile.name}
            onClick={() => onPick(tile.id)}
          >
            <span class="vsource__thumb">
              {tile.picture ? <img src={tile.picture} alt="" /> : <Icon name={tile.kind === "screen" ? "desktop_windows" : "tab"} size={22} />}
            </span>
            <span class="vsource__text">
              <strong>{tile.name}</strong>
              {tile.detail && <small>{tile.detail}</small>}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** The picture being sent, live. */
function LivePreview({ voice }: { voice: VoiceClient }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => video.current ? voice.preview(video.current) : undefined, [voice]);
  return (
    <span class="vshare__preview">
      <video ref={video} muted autoPlay playsInline aria-label="Preview of your screen share" />
      <span class="vshare__live">Live</span>
    </span>
  );
}

/**
 * The screens and windows to share, listed again every `refreshMs` while
 * `active` so the thumbnails stay current. `failed` once listing is refused.
 */
interface Listing {
  sources: Tile[];
  audio: boolean;
  /** Linux: the apps playing sound. */
  apps: SoundApp[];
}

function useSources(active: boolean, refreshMs: number): { list: Listing | null; failed: boolean } {
  const [list, setList] = useState<Listing | null>(null);
  const [failed, setFailed] = useState(false);
  const pictures = useRef<string[]>([]);
  const listed = useRef(false);

  useEffect(() => {
    if (!active || failed) return undefined;
    let current = true;
    let loading = false;
    const load = async () => {
      if (loading) return;
      loading = true;
      try {
        const found = await listCaptureSources();
        if (!current) return;
        const urls: string[] = [];
        const sources = found.sources.map((source) => {
          const picture = source.thumbnail ? URL.createObjectURL(new Blob([source.thumbnail as BlobPart], { type: "image/jpeg" })) : null;
          if (picture) urls.push(picture);
          return { ...source, picture };
        });
        for (const url of pictures.current) URL.revokeObjectURL(url);
        pictures.current = urls;
        listed.current = true;
        setList({ sources, audio: found.audio, apps: found.apps });
      } catch {
        // Once a list was shown, a failed refresh keeps it; a first failure means no listing here.
        if (current && !listed.current) setFailed(true);
      } finally {
        loading = false;
      }
    };
    void load();
    const timer = setInterval(() => void load(), refreshMs);
    return () => {
      current = false;
      clearInterval(timer);
    };
  }, [active, failed, refreshMs]);

  useEffect(() => () => {
    for (const url of pictures.current) URL.revokeObjectURL(url);
  }, []);

  return { list, failed };
}
