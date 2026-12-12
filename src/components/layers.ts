// Dialogs, viewers and popovers that sit over the app. They share one Escape:
// it closes only the newest open layer, so a confirm on top of a dialog closes
// alone. The right-click menu sits above all of these and handles its own.

import { useLayoutEffect, useRef } from "preact/hooks";

interface Layer {
  close: () => void;
}

/** Open layers, oldest first. */
const stack: Layer[] = [];

function onKey(event: KeyboardEvent) {
  // A field that uses Escape itself (a hotkey being captured, a menu) prevents it.
  if (event.key !== "Escape" || event.defaultPrevented || stack.length === 0) return;
  event.preventDefault();
  stack[stack.length - 1].close();
}

/** Registers an open layer, closed by Escape while it is the newest. */
export function useLayer(open: boolean, close: () => void): void {
  const latest = useRef(close);
  latest.current = close;
  useLayoutEffect(() => {
    if (!open) return undefined;
    const layer: Layer = { close: () => latest.current() };
    stack.push(layer);
    if (stack.length === 1) document.addEventListener("keydown", onKey);
    return () => {
      const at = stack.indexOf(layer);
      if (at >= 0) stack.splice(at, 1);
      if (stack.length === 0) document.removeEventListener("keydown", onKey);
    };
  }, [open]);
}

/**
 * Click handlers for a backdrop: it closes only when the press and the release
 * both land on the backdrop itself (or on an element marked `data-scrim`), so
 * dragging a slider or selecting text out of a dialog leaves it open.
 */
export function useScrimClose(close: () => void) {
  const down = useRef(false);
  const up = useRef(false);
  const onBackdrop = (event: Event) =>
    event.target === event.currentTarget || Boolean((event.target as Element | null)?.hasAttribute?.("data-scrim"));
  return {
    onPointerDown: (event: PointerEvent) => {
      down.current = onBackdrop(event);
      up.current = false;
    },
    onPointerUp: (event: PointerEvent) => {
      up.current = onBackdrop(event);
    },
    onClick: (event: MouseEvent) => {
      const shouldClose = down.current && up.current && onBackdrop(event);
      down.current = false;
      up.current = false;
      if (shouldClose) close();
    },
  };
}

const FOCUSABLE = "a[href], button:not(:disabled), input:not(:disabled):not([type=hidden]), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex='-1'])";
const FIELDS = "input:not(:disabled):not([type=hidden]), select:not(:disabled), textarea:not(:disabled)";

const visible = (element: HTMLElement) => !element.hidden && element.getClientRects().length > 0;

/** What Tab can reach inside `root`, in order. */
export function focusables(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(visible);
}

/**
 * Where focus goes when a dialog opens: the element marked `data-autofocus`,
 * else the first field, else the primary button, else the dialog itself.
 */
export function initialFocus(root: HTMLElement): HTMLElement {
  const marked = root.querySelector<HTMLElement>("[data-autofocus]");
  if (marked && visible(marked)) return marked;
  const field = [...root.querySelectorAll<HTMLElement>(FIELDS)].find(visible);
  if (field) return field;
  const primary = [...root.querySelectorAll<HTMLElement>(".button--primary:not(:disabled)")].find(visible);
  return primary ?? root;
}

/** Keeps Tab and Shift+Tab inside `root`. For its keydown handler. */
export function trapTab(event: KeyboardEvent, root: HTMLElement): void {
  if (event.key !== "Tab" || event.defaultPrevented) return;
  const items = focusables(root);
  if (items.length === 0) {
    event.preventDefault();
    return;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (event.shiftKey && (active === first || active === root || !root.contains(active))) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && (active === last || !root.contains(active))) {
    event.preventDefault();
    first.focus();
  }
}

/** What a closing menu had focus on, for a dialog its item opens to give focus back to. */
let handedOver: HTMLElement | null = null;

export function handOverFocus(element: HTMLElement | null): void {
  handedOver = element;
  window.setTimeout(() => {
    if (handedOver === element) handedOver = null;
  }, 0);
}

/**
 * Focuses into `root` when it mounts and, when it unmounts, gives focus back
 * to what had it before, unless the person has since moved focus elsewhere.
 */
export function useFocusReturn(root: { current: HTMLElement | null }, focusInside: (root: HTMLElement) => HTMLElement | null = initialFocus): void {
  useLayoutEffect(() => {
    const active = document.activeElement;
    const opener = active instanceof HTMLElement && active !== document.body ? active : handedOver;
    const box = root.current;
    box && focusInside(box)?.focus({ preventScroll: true });
    return () => {
      const active = document.activeElement;
      const lost = !active || active === document.body || Boolean(box?.contains(active));
      if (lost && opener && opener !== document.body && opener.isConnected) opener.focus({ preventScroll: true });
    };
  }, []);
}
