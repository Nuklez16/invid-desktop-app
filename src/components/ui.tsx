import type { ComponentChildren, InputHTMLAttributes } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import defaultAvatar from "../assets/brand/default-avatar.png";
import { loadAvatar } from "../services/api/client";
import type { Presence } from "../services/api/messages";
import { trapTab, useFocusReturn, useLayer, useScrimClose } from "./layers";
import { Glyph, isGlyph } from "./glyphs";

export function Icon({ name, size, fill, class: className }: { name: string; size?: number; fill?: boolean; class?: string }) {
  if (isGlyph(name)) return <Glyph name={name} size={size} class={className} />;
  return (
    <span
      class={`icon${fill ? " icon--fill" : ""}${className ? ` ${className}` : ""}`}
      style={size ? { fontSize: `${size}px` } : undefined}
      aria-hidden="true"
    >
      {name}
    </span>
  );
}

interface AvatarProps {
  name: string;
  src?: string | null;
  size?: number;
  round?: boolean;
  presence?: Presence | null;
  /** Shown in place of a picture, for a group. */
  icon?: string;
}

export function Avatar({ name, src, size = 36, round, presence, icon }: AvatarProps) {
  // The site's default picture until the account's own one has loaded.
  const [picture, setPicture] = useState(defaultAvatar);
  useEffect(() => {
    let current = true;
    setPicture(defaultAvatar);
    if (!icon) void loadAvatar(src).then((loaded) => { if (current && loaded) setPicture(loaded); });
    return () => { current = false; };
  }, [src, icon]);
  return (
    <span class="avatar" style={{ width: `${size}px`, height: `${size}px` }} title={name}>
      <span class={`avatar__face${round ? " avatar__face--round" : ""}`}>
        {icon ? <Icon name={icon} size={Math.round(size * 0.6)} /> : <img src={picture} alt="" />}
      </span>
      {presence && <span class={`avatar__dot avatar__dot--${presence}`} />}
    </span>
  );
}

export function Spinner({ label }: { label: string }) {
  return (
    <div class="busy" role="status">
      <span class="spinner" aria-hidden="true" />
      <span class="overline">{label}</span>
    </div>
  );
}

export function IconButton(props: {
  icon: string;
  label: string;
  onClick?: (event: MouseEvent) => void;
  size?: "sm" | "md";
  iconSize?: number;
  active?: boolean;
  outlined?: boolean;
  expanded?: boolean;
  children?: ComponentChildren;
}) {
  const { icon, label, onClick, size = "sm", iconSize, active, outlined, expanded, children } = props;
  return (
    <button
      type="button"
      class={`icon-button icon-button--${size}${active ? " is-active" : ""}${outlined ? " icon-button--outlined" : ""}`}
      aria-label={label}
      title={label}
      aria-expanded={expanded}
      onClick={onClick}
    >
      <Icon name={icon} size={iconSize} />
      {children}
    </button>
  );
}

export function EmptyState({ icon, title, sub }: { icon: string; title: string; sub: string }) {
  return (
    <div class="empty">
      <Icon name={icon} size={32} />
      <p class="empty__title">{title}</p>
      <p class="empty__sub">{sub}</p>
    </div>
  );
}

/**
 * Closes a popover on Escape (when it is the newest layer) or on a click
 * outside it. `roots` are the popover and the button that opens it; a click in
 * any other popover closes this one.
 */
export function useDismiss(open: boolean, close: () => void, ...roots: { current: Element | null }[]): void {
  useLayer(open, close);
  useEffect(() => {
    if (!open) return undefined;
    const onClick = (event: MouseEvent) => {
      const target = event.target as Node;
      if (!roots.some((root) => root.current?.contains(target))) close();
    };
    document.addEventListener("click", onClick);
    return () => document.removeEventListener("click", onClick);
  }, [open]);
}

/**
 * A modal dialog. It fits the window and scrolls its body, takes focus on
 * opening (the element marked `data-autofocus`, else the first field, else the
 * primary button), keeps Tab inside, and gives focus back when it closes.
 * Escape closes only the topmost dialog; the backdrop closes it only when a
 * click both starts and ends on it.
 */
export function Dialog({ title, onClose, children, footer }: {
  title: string;
  onClose: () => void;
  children: ComponentChildren;
  footer: ComponentChildren;
}) {
  const box = useRef<HTMLDivElement>(null);
  useLayer(true, onClose);
  useFocusReturn(box);
  const scrim = useScrimClose(onClose);
  return (
    <div class="scrim" {...scrim}>
      <div
        ref={box}
        class="dialog"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        onKeyDown={(event) => trapTab(event, box.current!)}
      >
        <div class="dialog__head">
          <h2 class="display-title">{title}</h2>
          <IconButton icon="close" label="Close" onClick={onClose} />
        </div>
        <div class="dialog__body">{children}</div>
        <div class="dialog__foot">{footer}</div>
      </div>
    </div>
  );
}

/** A glyph with a line through it: the icon subset has no "off" microphone. */
export function OffIcon({ name, size }: { name: string; size?: number }) {
  return <span class="icon-off"><Icon name={name} size={size} /></span>;
}

/** A failure's message. Native commands reject with the Rust error as a plain string. */
export function errorMessage(error: unknown, fallback = "Something went wrong. Try again."): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  return fallback;
}

export const isAbort = (error: unknown) => error instanceof DOMException && error.name === "AbortError";

/** A labelled on/off switch, with an optional line of explanation under the label. */
/**
 * A slider the app draws itself (base.css): left to the system, Windows paints
 * it in the user's accent colour. The filled part is the value's share of the
 * range, kept in --fill for the track's gradient.
 */
export function Range({ value, min, max, ...rest }: Omit<InputHTMLAttributes, "type" | "role" | "value" | "min" | "max" | "style"> & { value: number; min: number; max: number }) {
  const fill = max > min ? Math.min(100, Math.max(0, ((value - min) / (max - min)) * 100)) : 0;
  return <input {...rest} type="range" min={min} max={max} value={value} style={{ "--fill": `${fill}%` }} />;
}

export function Switch({ checked, label, hint, disabled, onChange }: { checked: boolean; label: string; hint?: string; disabled?: boolean; onChange: (checked: boolean) => void }) {
  return (
    <label class="switch">
      <input type="checkbox" role="switch" checked={checked} disabled={disabled} onChange={(event) => onChange(event.currentTarget.checked)} />
      <span class="switch__track" />
      <span class="switch__text"><span>{label}</span>{hint && <small>{hint}</small>}</span>
    </label>
  );
}
