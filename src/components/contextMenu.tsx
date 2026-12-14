import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { addToDictionary, ignoreWord, misspeltAt, suggest, type Word } from "../services/spell";
import { handOverFocus } from "./layers";
import { toast } from "./toast";
import { Icon } from "./ui";

interface MenuAction {
  icon?: string;
  label: string;
  /** Shortcut shown on the right, e.g. "Ctrl+C". */
  hint?: string;
  danger?: boolean;
  disabled?: boolean;
  /** Given the click, so an action can read Shift. */
  run: (event: MouseEvent) => void;
}

/** A row of quick reactions across the top of a message menu. */
interface MenuReactions {
  reactions: string[];
  onPick: (emoji: string) => void;
}

export type MenuEntry = MenuAction | MenuReactions | "rule";

interface Open {
  x: number;
  y: number;
  entries: MenuEntry[];
}

let show: (menu: Open | null) => void = () => undefined;

/** Drops empty entries and rules that would sit at an edge or next to another rule. */
function tidy(entries: (MenuEntry | false | null | undefined)[]): MenuEntry[] {
  const out: MenuEntry[] = [];
  for (const entry of entries) {
    if (!entry) continue;
    if (entry === "rule" && (!out.length || out.at(-1) === "rule")) continue;
    out.push(entry);
  }
  while (out.at(-1) === "rule") out.pop();
  return out;
}

/**
 * Opens the app's menu at the pointer in place of the WebView's own. Falsy
 * entries are skipped, so callers can write `condition && { … }`.
 */
export function openMenu(event: MouseEvent, entries: (MenuEntry | false | null | undefined)[]): void {
  event.preventDefault();
  event.stopPropagation();
  const tidied = tidy(entries);
  show(tidied.length ? { x: event.clientX, y: event.clientY, entries: tidied } : null);
}

const selectedText = () => window.getSelection()?.toString() ?? "";

/** Copies text to the clipboard; resolves false when the WebView refuses. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const field = document.createElement("textarea");
    field.value = text;
    field.style.position = "fixed";
    field.style.opacity = "0";
    document.body.append(field);
    field.select();
    const done = document.execCommand("copy");
    field.remove();
    return done;
  }
}

/** Copies a picture. The clipboard takes PNG only, so anything else is redrawn first. */
export async function copyImage(blob: Blob): Promise<void> {
  let png = blob;
  if (blob.type !== "image/png") {
    const bitmap = await createImageBitmap(blob);
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    canvas.getContext("2d")!.drawImage(bitmap, 0, 0);
    bitmap.close();
    png = await new Promise<Blob>((resolve, reject) => canvas.toBlob((out) => (out ? resolve(out) : reject(new Error("Could not copy the photo."))), "image/png"));
  }
  await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
}

/** Hands a picture to the WebView's download, which saves it to the Downloads folder. */
export function saveImage(blob: Blob, name: string): void {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(blob);
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
}

type Field = HTMLInputElement | HTMLTextAreaElement;

const TEXT_INPUTS = new Set(["text", "search", "email", "password", "url", "tel", "number", ""]);
function editableField(target: EventTarget | null): Field | null {
  const field = (target as Element | null)?.closest?.("input, textarea");
  if (field instanceof HTMLTextAreaElement) return field;
  if (field instanceof HTMLInputElement && TEXT_INPUTS.has(field.type)) return field;
  return null;
}

/**
 * Cut, Copy, Paste and Select all for a text field. `onImages` takes pictures
 * found on the clipboard instead of text, for the message box.
 */
export function editEntries(field: Field, onImages?: (files: File[]) => void): MenuEntry[] {
  const selected = field.selectionStart !== field.selectionEnd;
  const writable = !field.readOnly && !field.disabled;
  const secret = field instanceof HTMLInputElement && field.type === "password";
  return [
    { icon: "content_cut", label: "Cut", hint: "Ctrl+X", disabled: !selected || !writable || secret, run: () => { field.focus(); document.execCommand("cut"); } },
    { icon: "content_copy", label: "Copy", hint: "Ctrl+C", disabled: !selected || secret, run: () => { field.focus(); document.execCommand("copy"); } },
    { icon: "assignment", label: "Paste", hint: "Ctrl+V", disabled: !writable, run: () => void paste(field, onImages) },
    "rule",
    { icon: "done_all", label: "Select all", hint: "Ctrl+A", disabled: !field.value, run: () => { field.focus(); field.select(); } },
  ];
}

/**
 * A text field's menu: Cut, Copy, Paste and Select all, and over a misspelt
 * word (SpellLayer) its suggestions, Add to dictionary and Ignore first.
 */
export function openFieldMenu(event: MouseEvent, field: Field, onImages?: (files: File[]) => void): void {
  const edit = editEntries(field, onImages);
  const box = field instanceof HTMLTextAreaElement && !field.readOnly && !field.disabled ? field : null;
  const word = box && misspeltAt(box, event.clientX, event.clientY);
  if (!box || !word) return openMenu(event, edit);
  // The suggestions come from the checker's worker: hold the WebView's menu
  // back now, and open ours at the same place once they are in.
  event.preventDefault();
  event.stopPropagation();
  const at = { clientX: event.clientX, clientY: event.clientY, preventDefault() {}, stopPropagation() {} } as MouseEvent;
  void suggest(word.text).then((suggestions) => {
    openMenu(at, [
      ...suggestions.slice(0, 5).map((suggestion): MenuEntry => ({ label: suggestion, run: () => replaceWord(box, word, suggestion) })),
      !suggestions.length && { icon: "spellcheck", label: "No suggestions", disabled: true, run: () => undefined },
      "rule",
      { icon: "menu_book", label: "Add to dictionary", run: () => addToDictionary(word.text) },
      { icon: "visibility_off", label: "Ignore", run: () => ignoreWord(word.text) },
      "rule",
      ...edit,
    ]);
  });
}

/** Puts a suggestion in place of a word, as typing would: it can be undone. */
function replaceWord(field: HTMLTextAreaElement, word: Word, replacement: string): void {
  // The text may have changed while the menu was open.
  if (field.value.slice(word.start, word.end).replace(/’/gu, "'") !== word.text) return;
  field.focus();
  field.setSelectionRange(word.start, word.end);
  document.execCommand("insertText", false, replacement);
}

async function paste(field: Field, onImages?: (files: File[]) => void): Promise<void> {
  field.focus();
  try {
    if (onImages) {
      const files: File[] = [];
      for (const item of await navigator.clipboard.read()) {
        const type = item.types.find((kind) => kind.startsWith("image/"));
        if (type) files.push(new File([await item.getType(type)], `pasted.${type.split("/")[1]}`, { type }));
      }
      if (files.length) return onImages(files);
    }
    const text = await navigator.clipboard.readText();
    // insertText keeps the field's undo history and fires its input event.
    if (text) document.execCommand("insertText", false, text);
  } catch {
    toast("Couldn't paste", "Press Ctrl+V to paste instead.");
  }
}

const isReactions = (entry: MenuEntry): entry is MenuReactions => typeof entry === "object" && "reactions" in entry;

/**
 * Draws the open menu and, while mounted, stands in for the WebView's own
 * right-click menu: text fields get Cut, Copy and Paste, selected text gets
 * Copy, and anywhere else nothing opens. Shift + right-click keeps the
 * WebView's menu in development, for Inspect.
 */
export function ContextMenuHost() {
  const [menu, setMenu] = useState<Open | null>(null);
  const [place, setPlace] = useState<{ left: number; top: number } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  /** What had keyboard focus when the menu opened, to give it back. */
  const opener = useRef<HTMLElement | null>(null);

  useEffect(() => {
    show = (next) => {
      if (next && !box.current) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setPlace(null);
      setMenu(next);
    };
    const fallback = (event: MouseEvent) => {
      if (event.defaultPrevented || (import.meta.env.DEV && event.shiftKey)) return;
      const field = editableField(event.target);
      if (field) return openFieldMenu(event, field);
      // Only text selected where the pointer is, not a selection elsewhere.
      const selection = window.getSelection();
      const text = selectedText();
      if (text.trim() && selection?.containsNode(event.target as Node, true)) return openMenu(event, [{ icon: "content_copy", label: "Copy", hint: "Ctrl+C", run: () => void copyText(text) }]);
      event.preventDefault();
      show(null);
    };
    document.addEventListener("contextmenu", fallback);
    return () => {
      show = () => undefined;
      document.removeEventListener("contextmenu", fallback);
    };
  }, []);

  useEffect(() => {
    if (!menu) return undefined;
    const outside = (event: Event) => {
      if (!box.current?.contains(event.target as Node)) setMenu(null);
    };
    const close = () => setMenu(null);
    // Escape closes the menu wherever keyboard focus is.
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setMenu(null);
    };
    document.addEventListener("keydown", escape, true);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("wheel", outside, { capture: true, passive: true });
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      document.removeEventListener("keydown", escape, true);
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("wheel", outside, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  }, [menu]);

  // Open toward the bottom right of the pointer, flipping at the window's edges.
  useLayoutEffect(() => {
    if (!menu || !box.current) return;
    const { width, height } = box.current.getBoundingClientRect();
    const gap = 8;
    const left = menu.x + width + gap > innerWidth ? Math.max(gap, menu.x - width) : menu.x;
    const top = menu.y + height + gap > innerHeight ? Math.max(gap, menu.y - height) : menu.y;
    setPlace({ left, top });
  }, [menu]);

  // Closed with nothing else focused (Escape, Tab or a pick), focus goes back.
  useLayoutEffect(() => {
    if (!menu) return undefined;
    return () => {
      if (box.current && box.current.isConnected) return;
      const active = document.activeElement;
      const target = opener.current;
      if ((!active || active === document.body) && target && target !== document.body && target.isConnected) target.focus({ preventScroll: true });
    };
  }, [menu === null]);

  // Take keyboard focus once placed: a hidden element cannot be focused.
  useLayoutEffect(() => {
    if (place) box.current?.focus({ preventScroll: true });
  }, [place]);

  if (!menu) return null;

  function onKey(event: KeyboardEvent) {
    const items = [...box.current!.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      setMenu(null);
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      items[(at + step + items.length) % items.length]?.focus();
    } else if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      items[event.key === "Home" ? 0 : items.length - 1]?.focus();
    }
  }

  const pick = (run: () => void) => {
    setMenu(null);
    handOverFocus(opener.current);
    run();
  };

  return (
    <div
      ref={box}
      class="popover menu context-menu"
      role="menu"
      tabIndex={-1}
      style={place ? { left: `${place.left}px`, top: `${place.top}px` } : { left: `${menu.x}px`, top: `${menu.y}px`, visibility: "hidden" }}
      onKeyDown={onKey}
      onContextMenu={(event) => event.preventDefault()}
    >
      {menu.entries.map((entry, index) => {
        if (entry === "rule") return <span key={index} class="menu__rule" role="separator" />;
        if (isReactions(entry)) {
          return (
            <div key={index} class="context-menu__reactions" role="group" aria-label="Quick reactions">
              {entry.reactions.map((emoji) => (
                <button type="button" key={emoji} role="menuitem" aria-label={`React ${emoji}`} onClick={() => pick(() => entry.onPick(emoji))}>
                  {emoji}
                </button>
              ))}
            </div>
          );
        }
        return (
          <button
            type="button"
            key={index}
            role="menuitem"
            class={`menu__item menu__item--sm${entry.danger ? " is-danger" : ""}`}
            disabled={entry.disabled}
            onClick={(event) => pick(() => entry.run(event))}
          >
            {entry.icon && <Icon name={entry.icon} size={18} />}
            <span class="context-menu__label">{entry.label}</span>
            {entry.hint && <small class="context-menu__hint">{entry.hint}</small>}
          </button>
        );
      })}
    </div>
  );
}
