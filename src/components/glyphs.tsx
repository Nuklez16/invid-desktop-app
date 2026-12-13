// Icons the site's Material Symbols subset does not carry, drawn here as
// outlines on the same 24-unit grid so the bundled font stays the site's own.
// `Icon` draws one of these when asked for its name.

import type { ComponentChildren } from "preact";

const GLYPHS: Record<string, ComponentChildren> = {
  headphones: (
    <>
      <path d="M4 14v-2a8 8 0 0 1 16 0v2" />
      <rect x="3" y="13" width="5" height="7" rx="1.5" />
      <rect x="16" y="13" width="5" height="7" rx="1.5" />
    </>
  ),
  call_end: <path d="M3.5 14.5c-.8-.8-.8-2 0-2.8a12 12 0 0 1 17 0c.8.8.8 2 0 2.8l-1.2 1.2c-.5.5-1.3.5-1.9.1l-2.2-1.5a1.5 1.5 0 0 1-.6-1.2v-1.3a9.5 9.5 0 0 0-5.2 0v1.3c0 .5-.2.9-.6 1.2l-2.2 1.5c-.6.4-1.4.4-1.9-.1z" />,
  music_note: (
    <>
      <circle cx="9" cy="17.5" r="3" />
      <path d="M12 17.5V4h6v4h-6" />
    </>
  ),
  bookmark_remove: (
    <>
      <path d="M17 12v8l-5.5-2.5L6 20V6a2 2 0 0 1 2-2h4" />
      <path d="M15 6h6" />
    </>
  ),
  create_new_folder: (
    <>
      <path d="M3 7a2 2 0 0 1 2-2h4.5l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
      <path d="M12 10.5v5M9.5 13h5" />
    </>
  ),
  check_box: (
    <>
      <rect x="4" y="4" width="16" height="16" rx="2" />
      <path d="m8 12.2 2.8 2.8L16 9.5" />
    </>
  ),
  check_box_outline_blank: <rect x="4" y="4" width="16" height="16" rx="2" />,
  coffee: (
    <>
      <path d="M4 5h13v7a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5z" />
      <path d="M17 7h1.5a2.5 2.5 0 0 1 0 5H17M4 20h14" />
    </>
  ),
};

/** Whether a name is drawn here, not by the icon font. */
export const isGlyph = (name: string) => Object.hasOwn(GLYPHS, name);

/** One of the icons above, sized by the font size around it like a font icon. */
export function Glyph({ name, size, class: className }: { name: string; size?: number; class?: string }) {
  return (
    <svg
      class={`icon glyph${className ? ` ${className}` : ""}`}
      style={size ? { fontSize: `${size}px` } : undefined}
      viewBox="0 0 24 24"
      aria-hidden="true"
    >
      {GLYPHS[name]}
    </svg>
  );
}
