// Moving someone between voice channels as in TeamSpeak 3: press on them,
// move, and they are held (their row dims and their name follows the
// pointer); let go over a voice channel to move them there. Letting go
// anywhere else, or Escape, puts them back. Only people this person may move;
// never themselves, who join a channel by double-clicking it. The cursor
// stays as it is.

import { useEffect, useRef, useState } from "preact/hooks";
import { Avatar } from "../../components/ui";
import type { Member } from "../../services/voice/types";

/** How far the pointer moves, in pixels, before a press becomes holding someone. */
const HOLD_AFTER_PX = 5;

/** Marks a voice channel's block as a place to drop someone, with its id. */
export const DROP_ATTR = "data-voice-drop";

interface Press {
  member: Member;
  pointerId: number;
  x: number;
  y: number;
}

export interface MemberDrag {
  /** Who is held, and where the pointer is. */
  held: { member: Member; x: number; y: number } | null;
  /** The channel under the pointer while someone is held. */
  over: string | null;
  /** For a person's row: starts a press. */
  press(event: PointerEvent, member: Member): void;
  /** True for the click that ends a drag, which must not open the person's menu. */
  swallowClick(): boolean;
}

export function useMemberDrag(drop: (memberId: number, channelId: string) => void): MemberDrag {
  const [held, setHeld] = useState<MemberDrag["held"]>(null);
  const [over, setOver] = useState<string | null>(null);
  /** When the last drag ended; the click a release on the row itself makes comes right after. */
  const endedAt = useRef(0);
  const dropRef = useRef(drop);
  dropRef.current = drop;
  /** Ends the press in progress, if any. */
  const stop = useRef<() => void>(() => undefined);
  useEffect(() => () => stop.current(), []);

  // Listening starts in the pointerdown itself, so no early move is missed.
  const start = (press: Press) => {
    stop.current();
    let holding = false;
    let target: string | null = null;
    const targetAt = (x: number, y: number): string | null => {
      const element = document.elementFromPoint(x, y)?.closest(`[${DROP_ATTR}]`);
      const id = element?.getAttribute(DROP_ATTR) ?? null;
      return id && id !== press.member.channelId ? id : null;
    };
    const move = (event: PointerEvent) => {
      if (event.pointerId !== press.pointerId) return;
      if (!holding) {
        if (Math.hypot(event.clientX - press.x, event.clientY - press.y) < HOLD_AFTER_PX) return;
        holding = true;
        // No text selected while holding.
        document.documentElement.classList.add("is-holding-member");
        window.getSelection()?.removeAllRanges();
      }
      event.preventDefault();
      target = targetAt(event.clientX, event.clientY);
      setHeld({ member: press.member, x: event.clientX, y: event.clientY });
      setOver(target);
    };
    const up = (event: PointerEvent) => {
      if (event.pointerId !== press.pointerId) return;
      if (holding) {
        endedAt.current = performance.now();
        const at = targetAt(event.clientX, event.clientY) ?? target;
        if (at) dropRef.current(press.member.id, at);
      }
      end();
    };
    const cancel = (event: PointerEvent) => {
      if (event.pointerId === press.pointerId) end();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !holding) return;
      event.preventDefault();
      event.stopPropagation();
      // The release that follows is not a click on the row.
      endedAt.current = performance.now();
      end();
    };
    function end() {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("blur", end);
      document.removeEventListener("keydown", key, true);
      document.documentElement.classList.remove("is-holding-member");
      stop.current = () => undefined;
      setHeld(null);
      setOver(null);
    }
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("blur", end);
    document.addEventListener("keydown", key, true);
    stop.current = end;
  };

  return {
    held,
    over,
    press: (event, member) => {
      if (event.button !== 0) return;
      start({ member, pointerId: event.pointerId, x: event.clientX, y: event.clientY });
    },
    swallowClick: () => {
      const recent = performance.now() - endedAt.current < 400;
      endedAt.current = 0;
      return recent;
    },
  };
}

/** The held person's name, following the pointer. */
export function HeldMember({ held }: { held: NonNullable<MemberDrag["held"]> }) {
  return (
    <div class="vheld" style={{ transform: `translate(${held.x + 14}px, ${held.y + 10}px)` }} aria-hidden="true">
      <Avatar name={held.member.username} src={held.member.avatar} size={20} round />
      <span>{held.member.username}</span>
    </div>
  );
}
