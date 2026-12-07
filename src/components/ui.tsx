import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import type { Presence } from "../services/api/messages";

export function Icon({ name, size, fill, class: className }: { name: string; size?: number; fill?: boolean; class?: string }) {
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

export function initials(name: string): string {
  const words = name.replace(/[^\p{L}\p{N}\s]/gu, " ").trim().split(/\s+/).filter(Boolean);
  const letters = words.length > 1 ? words[0][0] + words[1][0] : (words[0] ?? name).slice(0, 2);
  return letters.toUpperCase() || "?";
}

interface AvatarProps {
  name: string;
  src?: string | null;
  size?: number;
  round?: boolean;
  presence?: Presence | null;
  /** Colour of the ring around the presence dot: the surface the avatar sits on. */
  icon?: string;
}

export function Avatar({ name, src, size = 36, round, presence, icon }: AvatarProps) {
  const [failed, setFailed] = useState(false);
  useEffect(() => setFailed(false), [src]);
  return (
    <span class="avatar" style={{ width: `${size}px`, height: `${size}px` }}>
      <span class={`avatar__face${round ? " avatar__face--round" : ""}`} style={{ fontSize: `${Math.round(size / 3)}px` }}>
        {icon ? <Icon name={icon} size={Math.round(size * 0.6)} /> : initials(name)}
        {src && !failed && <img src={src} alt="" loading="lazy" onError={() => setFailed(true)} />}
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

/** Closes a popover on Escape or a click outside the element marked `data-popover`. */
export function useDismiss(open: boolean, close: () => void): void {
  useEffect(() => {
    if (!open) return undefined;
    const onClick = (event: MouseEvent) => {
      if (!(event.target as Element).closest?.("[data-popover]")) close();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    document.addEventListener("click", onClick);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("click", onClick);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);
}

export function Dialog({ title, onClose, children, footer }: {
  title: string;
  onClose: () => void;
  children: ComponentChildren;
  footer: ComponentChildren;
}) {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);
  return (
    <div class="scrim" onClick={onClose}>
      <div class="dialog" role="dialog" aria-modal="true" aria-label={title} onClick={(event) => event.stopPropagation()}>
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

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "Something went wrong. Try again.";
}

export const isAbort = (error: unknown) => error instanceof DOMException && error.name === "AbortError";
