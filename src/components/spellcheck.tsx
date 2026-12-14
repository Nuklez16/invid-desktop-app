import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { misspelt, onSpellChange, registerField, spellEnabled, wordsToCheck, type Word } from "../services/spell";

/** What the layer copies from its field, so its text wraps line for line. */
const COPIED = [
  "fontFamily", "fontSize", "fontWeight", "fontStyle", "fontStretch", "fontVariant", "fontFeatureSettings", "fontVariationSettings",
  "letterSpacing", "wordSpacing", "lineHeight", "textTransform", "textIndent", "tabSize", "direction", "textAlign",
  "paddingTop", "paddingLeft", "paddingBottom", "borderTopWidth", "borderRightWidth", "borderBottomWidth", "borderLeftWidth", "borderRadius",
] as const;

/**
 * Wavy underlines under the misspelt words of a text box. Put it straight
 * after the textarea: it lies over the box with the same font, padding and
 * wrapping, its text invisible, and follows the box's scrolling. A right-click
 * on an underlined word offers suggestions (openFieldMenu in contextMenu.tsx).
 */
export function SpellLayer({ field }: { field: { readonly current: HTMLTextAreaElement | null } }) {
  const layer = useRef<HTMLDivElement>(null);
  const text = useRef<HTMLDivElement>(null);
  const sync = useRef<() => void>(() => undefined);

  useLayoutEffect(() => {
    const box = field.current;
    const over = layer.current;
    const inner = text.current;
    if (!box || !over || !inner) return undefined;
    let drawn = "";
    let styled = false;

    const restyle = () => {
      const style = getComputedStyle(box);
      for (const name of COPIED) over.style[name] = style[name];
      // The box's own scrollbar narrows its text; leave the same room.
      const scrollbar = box.offsetWidth - box.clientWidth - parseFloat(style.borderLeftWidth) - parseFloat(style.borderRightWidth);
      over.style.paddingRight = `${parseFloat(style.paddingRight) + Math.max(0, scrollbar)}px`;
      styled = true;
    };

    const place = () => {
      over.style.top = `${box.offsetTop}px`;
      over.style.left = `${box.offsetLeft}px`;
      over.style.width = `${box.offsetWidth}px`;
      over.style.height = `${box.offsetHeight}px`;
      inner.style.transform = `translate(${-box.scrollLeft}px, ${-box.scrollTop}px)`;
    };

    const draw = () => {
      const on = spellEnabled() && !box.disabled && !box.readOnly && box.offsetParent !== null;
      over.hidden = !on;
      if (!on) {
        drawn = "";
        return;
      }
      if (!styled) restyle();
      const value = box.value;
      const typing = document.activeElement === box && box.selectionStart === box.selectionEnd ? box.selectionEnd : null;
      const wrong = wordsToCheck(value, typing).filter((word) => misspelt(word.text));
      const key = `${value}\u0000${wrong.map((word) => word.start).join(",")}`;
      if (key !== drawn) {
        drawn = key;
        const parts: Node[] = [];
        let at = 0;
        for (const word of wrong) {
          parts.push(document.createTextNode(value.slice(at, word.start)));
          const mark = document.createElement("span");
          mark.className = "spell__wrong";
          mark.dataset.start = String(word.start);
          mark.dataset.end = String(word.end);
          mark.textContent = value.slice(word.start, word.end);
          parts.push(mark);
          at = word.end;
        }
        // A final line break needs something after it to take up its line.
        parts.push(document.createTextNode(`${value.slice(at)}​`));
        inner.replaceChildren(...parts);
      }
      place();
    };
    sync.current = draw;

    const resized = () => {
      styled = false;
      draw();
    };
    const caretMoved = () => {
      if (document.activeElement === box) draw();
    };
    const observer = new ResizeObserver(resized);
    observer.observe(box);
    box.addEventListener("input", draw);
    box.addEventListener("scroll", place);
    box.addEventListener("focus", draw);
    box.addEventListener("blur", draw);
    document.addEventListener("selectionchange", caretMoved);
    const stop = onSpellChange(draw);
    const unregister = registerField(box, (x, y) => {
      for (const mark of inner.querySelectorAll<HTMLElement>(".spell__wrong")) {
        for (const rect of mark.getClientRects()) {
          if (x >= rect.left && x <= rect.right && y >= rect.top - 2 && y <= rect.bottom + 2) {
            return { start: Number(mark.dataset.start), end: Number(mark.dataset.end), text: (mark.textContent ?? "").replace(/’/gu, "'") } satisfies Word;
          }
        }
      }
      return null;
    });
    draw();
    return () => {
      observer.disconnect();
      box.removeEventListener("input", draw);
      box.removeEventListener("scroll", place);
      box.removeEventListener("focus", draw);
      box.removeEventListener("blur", draw);
      document.removeEventListener("selectionchange", caretMoved);
      stop();
      unregister();
    };
  }, [field.current]);

  // The box's value can change without an input event (a draft set, a message sent).
  useEffect(() => sync.current());

  return (
    <div class="spell" ref={layer} aria-hidden="true" hidden>
      <div class="spell__text" ref={text} />
    </div>
  );
}
