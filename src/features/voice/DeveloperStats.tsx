import { useEffect, useState } from "preact/hooks";
import { Icon } from "../../components/ui";
import type { VoiceClient } from "../../services/voice/client";
import { describeStats, type StatLine } from "../../services/voice/developerStats";

/** How often the figures are read again; the engine reports once a second. */
const EVERY_MS = 1_000;

/**
 * Developer statistics, live while in voice: the engine's timing and
 * connection figures, with a warning mark on any outside a healthy range.
 * Hover a figure for what it means.
 */
export function DeveloperStats({ voice }: { voice: VoiceClient }) {
  const [lines, setLines] = useState<StatLine[] | null>(null);
  useEffect(() => {
    let current = true;
    const read = () => void voice.mediaFigures().then(
      (figures) => { if (current) setLines(figures ? describeStats(figures) : null); },
      () => { if (current) setLines(null); },
    );
    read();
    const timer = window.setInterval(read, EVERY_MS);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [voice]);

  if (!lines) return <p class="vstats__empty">Join a voice channel to see figures. They update every second.</p>;
  return (
    <dl class="vinfo vstats" aria-label="Developer statistics" aria-live="off">
      {lines.map((line) => (
        <div key={line.key} title={line.hint}>
          <dt>{line.label}</dt>
          <dd class={line.warn ? "vstats__warn" : undefined}>
            {line.warn && <Icon name="warning" size={14} />}
            {line.value}
            {line.warn && <span class="visually-hidden"> (outside the usual range)</span>}
          </dd>
        </div>
      ))}
    </dl>
  );
}
