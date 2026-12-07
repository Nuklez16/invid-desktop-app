import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import defaultAvatar from "../assets/brand/default-avatar.png";
import { loadAvatar } from "../services/api/client";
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

/** A failure's message. Native commands reject with the Rust error as a plain string. */
export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  return "Something went wrong. Try again.";
}

export const isAbort = (error: unknown) => error instanceof DOMException && error.name === "AbortError";
