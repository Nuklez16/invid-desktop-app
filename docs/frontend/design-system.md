# Desktop design system

The visual baseline is Invid.au's public graphite kit in `/srv/invid/app/current/docs/frontend/` (`kit.md`, `token-map.md`, `typography.md`), as composed in the "Invid Desktop" Claude Design project. Shared values live in `src/styles/tokens.css`.

## Surface and emphasis

| Role | Token | Value |
| --- | --- | --- |
| Canvas, title bar, conversation | `--ui-canvas` | `#0B0B0C` |
| Sidebar, details panel, inputs | `--ui-sunken` | `#0F0F10` |
| Cards, dialogs, popovers | `--ui-surface` | `#141415` |
| Hover, selection, secondary buttons | `--ui-raised` | `#1B1B1D` |
| Floating toolbars (a message's action bar) | `--ui-overlay` | `#232325` |
| Avatar and chip fill | `--ui-muted-fill` | `#26262A` |
| Dividers and control borders | `--ui-border`, `--ui-control-border`, `--ui-control-hover` | `#232325`, `#2E2E31`, `#45454A` |
| Primary, secondary, metadata and disabled text | `--ui-text`, `--ui-text-2`, `--ui-text-3`, `--ui-disabled` | `#F4F4F5`, `#D4D4D8`, `#8B8B91`, `#5E5E64` |
| Accent, hover and links | `--ui-accent`, `--ui-accent-hover`, `--ui-accent-text` | `#F22043`, `#D01A3A`, `#FF5C78` |
| Destructive text | `--ui-danger-text` | `#FF8A9E` |
| Online, idle and mentions | `--ui-online`, `--ui-warn` | `#4ADE80`, `#FBBF24` |
| Success tint (setup's finished check) | `--ui-online-tint` | `#4ADE80` at 12% |
| Informational | `--ui-info` | `#7FB0F0` |

Layouts sit on a 4px grid. Controls use a 4px radius, panels and dialogs 6px, counts and presence dots are fully rounded. Controls are 28px (compact), 36px (default) and 44px (auth and recipient fields). The title bar is 64px, its window controls 36x36, and pane headers 72px.

## Typography, icons and brand

Paths, file names and versions use `--ui-font-mono` (the system monospace). Inter Variable is the UI and reading face at 14px, with 13px for secondary controls and 12px for metadata. Saira Condensed 700, uppercase, is used for screen and dialog titles (20px) and the log-in heading (28px). Overlines are 11px, 600 weight, uppercase with 0.1em tracking. The "Invid.au" wordmark in the title bar is Causten Bold.

Icons are Material Symbols Outlined ligatures from the site's subset font (`config/iconFontManifest.json` in the web checkout); an icon name outside that subset renders as text. Either add it to the site subset and re-copy the font, or draw it as an outline on the same 24-unit grid in `src/components/glyphs.tsx`: `Icon` draws a name found there as inline SVG, so call sites do not change. Window controls are line glyphs too, drawn inline in `src/components/window.tsx`. All fonts, the brand mark and the message sound are bundled under `src/assets/` from the web checkout's `static/` folder.

## Component patterns

| Pattern | Class | Notes |
| --- | --- | --- |
| Buttons | `.button`, `--primary`, `--ghost`, `--sm`, `--lg`, `.icon-button` | Secondary by default. One primary action per view. |
| Inputs | `.input`, `.field`, `.search`, `.check`, `.switch` (`Switch`), `.chips` | Accent border and focus ring on focus. Labels are always visible. `Switch` is the on/off row with an optional hint line. |
| Avatars | `.avatar` (`Avatar` component) | The site's default picture (`src/assets/brand/default-avatar.png`) until the account's own one loads. Pictures are fetched through `loadAvatar`, because the site serves them with a same-site resource policy that an `<img>` in the WebView cannot pass. Square in lists, round for message authors and the account. The presence dot takes its ring colour from `--surface`, set by the container it sits on. |
| Popovers and menus | `.popover`, `.menu`, `.menu__item` | Close on Escape (when they are the topmost layer) or an outside click (`useDismiss`). |
| Right-click menu | `.context-menu` (`openMenu`, `ContextMenuHost`) | Opened at the pointer, or by the context-menu key or Shift+F10 on a focused row. Arrow keys, Home and End move through it; Escape or Tab closes it. Editable fields get Cut, Copy, Paste and Select all; selected text gets Copy. |
| Dialogs | `.scrim`, `.dialog` (`Dialog` component) | Settings and confirmations. The backdrop starts below the title bar, so the window can still be moved. A dialog fits the window: head and buttons stay put and `.dialog__body` scrolls. On every open it focuses the element marked `data-autofocus`, else the first field, else the primary button; Tab stays inside, and focus goes back to what opened it. Escape closes only the topmost layer; the backdrop closes it only when the press and the release both land on it. |
| Viewers | `.lightbox`, `.vlightbox` | Full-size photos and images, below the title bar. |
| Feedback | `.spinner`, `.alert`, `.toast`, `.empty`, `.count` | Toasts appear under the title bar for five seconds. |
| Title bar | `.titlebar` (`BrandMark`, `WindowControls`) | Brand, inbox and notification buttons with unread badges, window controls. Also the window drag region. The setup window uses the same brand and controls without maximise. |
| Setup | `.setup`, `.setup__card` | 560px card with the accent top rule, a three-step bar, and the options, progress and outcome bodies. |
| Conversation list | `.sidebar`, `.row` | 300px. Selected row is raised with an accent edge. |
| Conversation | `.thread`, `.message`, `.composer`, `.details` | Each message takes focus with Tab. Its actions appear on hover or while focus is anywhere inside it (`:focus-within`), and the context-menu key or Shift+F10 opens its menu. Below 1100px the details panel floats over the conversation. |
| Voice sidebar | `.vserver`, `.vcategory`, `.channel__row`, `.vmember` | Server header and switcher, collapsible categories, text channels with unread counts, voice channels with the people in them and a places-taken count, their signal bars and flags (away, muted, keys changed). A category shows its custom picture (`.vcategory__image`, 16px) in place of its icon when the server has one. People rows keep a 4px gap so the speaking ring never touches the next. A channel being dragged dims, and the drop line (`.is-before`, `.is-after`) is drawn over the rows, in the gap, in the accent colour. |
| Channel chat | `.chat`, `.line`, `.line__tools` | Same focus behaviour as `.message`: `.line` is focusable and its toolbar shows on hover, `:focus-within` or while its picker is open (`.is-active`). |
| Voice bar | `.voicebar` | Above the account on every screen while connected: channel name, Live tag, Mute, Deafen and a More menu. |
| Screen share popover | `.vshare`, `.vsource`, `.vsegmented` | Opens above the voice bar. Screens and Windows as a radio group of thumbnails, segmented buttons for resolution and frame rate, a switch for audio. |
| Settings | `.vsettings`, `.vsettings__tabs` | One dialog with a vertical tab list and a panel. |
| Channel info | `.vinfo` | The details panel's layout, beside channel chat. It has its own title, divider and spacing rules rather than the Client info dialog's (its `dl` rules are scoped to `.vinfo`). |
| Members panel | `.vmembers`, `.vmrow` | A details panel beside channel chat: a "Members" head with "N online · M members", a search field and a Status / Role switch (`.vsegmented`), then sections headed by a coloured dot and "LABEL — count". By status the sections are Online, Idle and Offline; by role, each person's highest role (its colour) and No role. One 32px row per person: avatar with presence dot, name in role colour, a shield for Admins, a detail line beneath ("In <channel>" with a green speaker, "Away: …" with an amber clock, "Online, not in a channel" or "Last seen …"), and, grouped by status, a pill with their highest role and "+N" for more. Offline rows are faded. Rows are buttons; one takes Tab and the arrow keys move between them. |
| Count badge | `.vbadge` | The new-entries count on a button's corner, as on the channel header's More: a circle for one digit, a pill for more, with a ring in the pane's colour parting it from the button, and tabular digits. |
| Panes | `.pane`, `.tabs`, `.friend`, `.suggestions` | Friends and New message share the pane header. |

## Stacking

Everything that sits over the page takes its `z-index` from the scale in `tokens.css`, lowest first. Numbers below 30 are local to one component, such as a toolbar over its message.

| Layer | Token | Value |
| --- | --- | --- |
| Popovers, menus and pickers anchored in the page | `--ui-z-popover` | 30 |
| Title bar | `--ui-z-titlebar` | 50 |
| Reaction picker, which may reach up over the title bar | `--ui-z-floating` | 55 |
| Dialogs and their backdrop | `--ui-z-dialog` | 60 |
| Photo and image viewers | `--ui-z-viewer` | 65 |
| Update card opened from the tray menu | `--ui-z-overlay` | 75 |
| Right-click menu | `--ui-z-menu` | 80 |
| Toasts | `--ui-z-toast` | 90 |

Dialogs, viewers and popovers register with `useLayer` (`src/components/layers.ts`) so one Escape closes only the newest. The right-click menu sits above them and handles its own keys.

## Where styles go

Put reusable components in `src/components/` and their styles in `src/styles/base.css`. Keep layout rules in `shell.css` (title bar, log-in, loading, the update overlay), `messages.css` (inbox, friends, compose, and the direct message box, which matches the voice one), `setup.css` (the setup window) or `tray.css` (the tray menu window). Voice mode's styles are in `src/styles/voice/`, loaded after `messages.css` through `index.css` in this order: `forms.css` (dialog forms, the certificate fingerprint, the create and edit channel or category form: `.vchannel-form*`, `.vname`, `.vicons`, `.vicon`), `sidebar.css` (server header and switcher, categories and their pictures, channels, people, drag targets), `main.css` (connect card, channel layout and header, Channel info, the count badge), `members.css` (the Members panel), `connection.css` (the connection pane: `.vstate*`, the card shown while a server is connecting, reconnecting or ended), `log.css` (the server log panel, and the thread tabs' `.vchip`), `stage.css` (screen shares), `chat.css` (messages, toolbar, editing, reactions, reply lines and their thumbnails, reply bar, message box), `emoji.css` (emoji, picker, suggestions, typing), `media.css` (image gallery, attachments, pending tray, viewer, decrypting placeholders), `voicebar.css` (the voice bar and the screen share popover), `settings.css` (the tabs of Settings, and the `.vmode` choices the channel type picker `.vkind` builds on), `dialogs.css` (Client info, channel files and upload rows), `e2ee.css` (sealed text, flags, the channel lock, security codes and devices) and `mentions.css` (the @ picker above the message box, mention pills in messages, and the highlight of a message that mentions you).
