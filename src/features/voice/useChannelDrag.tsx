// Reordering channels by dragging their rows, for people with channel.manage:
// press on a channel and move, and a line above or below the row under the
// pointer (by its midpoint) shows where it lands; let go to put it there. A
// channel lands only among channels of its own kind and category. Escape,
// leaving the window or letting go elsewhere cancels. Pointer events as in
// useMemberDrag, which it lives beside: a press on a person never starts a
// channel drag, since only the channel's own row starts one.

import { useEffect, useRef, useState } from "preact/hooks";
import { reorderedIds } from "../../services/voice/channelList";
import type { Category, Channel } from "../../services/voice/types";

/** How far the pointer moves, in pixels, before a press becomes a drag. */
const DRAG_AFTER_PX = 5;

/** Marks a channel's block (its row and the people under it) with its id. */
export const CHANNEL_ATTR = "data-voice-channel";

export interface ChannelDrop {
  id: string;
  edge: "before" | "after";
}

export interface ChannelDrag {
  /** The channel being dragged. */
  dragging: string | null;
  /** Where it would land. */
  drop: ChannelDrop | null;
  /** For a channel's row: starts a press. */
  press(event: PointerEvent, channel: Channel): void;
  /** True for the click that ends a drag, which must not select the channel. */
  swallowClick(): boolean;
}

export function useChannelDrag(channels: Channel[], categories: Category[], reorder: (ids: string[]) => void): ChannelDrag {
  const [dragging, setDragging] = useState<string | null>(null);
  const [drop, setDrop] = useState<ChannelDrop | null>(null);
  const endedAt = useRef(0);
  const latest = useRef({ channels, categories, reorder });
  latest.current = { channels, categories, reorder };
  const stop = useRef<() => void>(() => undefined);
  useEffect(() => () => stop.current(), []);

  const start = (channel: Channel, pointerId: number, x0: number, y0: number) => {
    stop.current();
    let active = false;
    let landing: ChannelDrop | null = null;
    const landingAt = (x: number, y: number): ChannelDrop | null => {
      const element = document.elementFromPoint(x, y)?.closest(`[${CHANNEL_ATTR}]`);
      const id = element?.getAttribute(CHANNEL_ATTR);
      if (!element || !id) return null;
      const box = element.getBoundingClientRect();
      const edge = y < box.top + box.height / 2 ? "before" : "after";
      const { channels, categories } = latest.current;
      return reorderedIds(channels, categories, channel.id, id, edge) ? { id, edge } : null;
    };
    const move = (event: PointerEvent) => {
      if (event.pointerId !== pointerId) return;
      if (!active) {
        if (Math.hypot(event.clientX - x0, event.clientY - y0) < DRAG_AFTER_PX) return;
        active = true;
        document.documentElement.classList.add("is-dragging-channel");
        window.getSelection()?.removeAllRanges();
        setDragging(channel.id);
      }
      event.preventDefault();
      landing = landingAt(event.clientX, event.clientY);
      setDrop(landing);
    };
    const up = (event: PointerEvent) => {
      if (event.pointerId !== pointerId) return;
      if (active) {
        endedAt.current = performance.now();
        const at = landingAt(event.clientX, event.clientY) ?? landing;
        const { channels, categories, reorder } = latest.current;
        const ids = at && reorderedIds(channels, categories, channel.id, at.id, at.edge);
        if (ids) reorder(ids);
      }
      end();
    };
    const cancel = (event: PointerEvent) => {
      if (event.pointerId === pointerId) end();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !active) return;
      event.preventDefault();
      event.stopPropagation();
      endedAt.current = performance.now();
      end();
    };
    function end() {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("blur", end);
      document.removeEventListener("keydown", key, true);
      document.documentElement.classList.remove("is-dragging-channel");
      stop.current = () => undefined;
      setDragging(null);
      setDrop(null);
    }
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("blur", end);
    document.addEventListener("keydown", key, true);
    stop.current = end;
  };

  return {
    dragging,
    drop,
    press: (event, channel) => {
      if (event.button !== 0) return;
      start(channel, event.pointerId, event.clientX, event.clientY);
    },
    swallowClick: () => {
      const recent = performance.now() - endedAt.current < 400;
      endedAt.current = 0;
      return recent;
    },
  };
}
