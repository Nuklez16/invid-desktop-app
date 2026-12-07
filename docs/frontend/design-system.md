# Desktop design system

The visual baseline is Invid.au's public graphite kit in `/srv/invid/app/current/docs/frontend/` (`kit.md`, `token-map.md`, `typography.md`), as composed in the "Invid Desktop" Claude Design project. Shared values live in `src/styles/tokens.css`.

## Surface and emphasis

| Role | Token | Value |
| --- | --- | --- |
| Canvas, title bar, conversation | `--ui-canvas` | `#0B0B0C` |
| Sidebar, details panel, inputs | `--ui-sunken` | `#0F0F10` |
| Cards, dialogs, popovers | `--ui-surface` | `#141415` |
| Hover, selection, secondary buttons | `--ui-raised` | `#1B1B1D` |
| Avatar and chip fill | `--ui-muted-fill` | `#26262A` |
| Dividers and control borders | `--ui-border`, `--ui-control-border`, `--ui-control-hover` | `#232325`, `#2E2E31`, `#45454A` |
| Primary, secondary, metadata and disabled text | `--ui-text`, `--ui-text-2`, `--ui-text-3`, `--ui-disabled` | `#F4F4F5`, `#D4D4D8`, `#8B8B91`, `#5E5E64` |
| Accent, hover and links | `--ui-accent`, `--ui-accent-hover`, `--ui-accent-text` | `#F22043`, `#D01A3A`, `#FF5C78` |
| Destructive text | `--ui-danger-text` | `#FF8A9E` |
| Online, idle and mentions | `--ui-online`, `--ui-warn` | `#4ADE80`, `#FBBF24` |
| Success tint (setup's finished check) | `--ui-online-tint` | `#4ADE80` at 12% |
| Informational | `--ui-info` | `#7FB0F0` |

Layouts sit on a 4px grid. Controls use a 4px radius, panels and dialogs 6px, counts and presence dots are fully rounded. Controls are 28px (compact), 36px (default) and 44px (auth and recipient fields). The title bar is 64px and pane headers 72px.

## Typography, icons and brand

Paths, file names and versions use `--ui-font-mono` (the system monospace). Inter Variable is the UI and reading face at 14px, with 13px for secondary controls and 12px for metadata. Saira Condensed 700, uppercase, is used for screen and dialog titles (20px) and the log-in heading (28px). Overlines are 11px, 600 weight, uppercase with 0.1em tracking. The "Invid.au" wordmark in the title bar is Causten Bold.

Icons are Material Symbols Outlined ligatures from the site's subset font (`config/iconFontManifest.json` in the web checkout); an icon name outside that subset renders as text, so add it to the site subset and re-copy the font first. All fonts, the brand mark and the message sound are bundled under `src/assets/` from the web checkout's `static/` folder.

## Component patterns

| Pattern | Class | Notes |
| --- | --- | --- |
| Buttons | `.button`, `--primary`, `--ghost`, `--sm`, `--lg`, `.icon-button` | Secondary by default. One primary action per view. |
| Inputs | `.input`, `.field`, `.search`, `.check`, `.switch`, `.chips` | Accent border and focus ring on focus. Labels are always visible. |
| Avatars | `.avatar` (`Avatar` component) | The site's default picture (`src/assets/brand/default-avatar.png`) until the account's own one loads. Pictures are fetched through `loadAvatar`, because the site serves them with a same-site resource policy that an `<img>` in the WebView cannot pass. Square in lists, round for message authors and the account. The presence dot takes its ring colour from `--surface`, set by the container it sits on. |
| Popovers and menus | `.popover`, `.menu`, `.menu__item` | Close on Escape or an outside click (`useDismiss`). |
| Dialogs | `.scrim`, `.dialog` (`Dialog` component) | Settings and confirmations for block, leave and delete. |
| Feedback | `.spinner`, `.alert`, `.toast`, `.empty`, `.count` | Toasts appear under the title bar for five seconds. |
| Title bar | `.titlebar` (`BrandMark`, `WindowControls`) | Brand, inbox and notification buttons with unread badges, window controls. Also the window drag region. The setup window uses the same brand and controls without maximise. |
| Setup | `.setup`, `.setup__card` | 560px card with the accent top rule, a three-step bar, and the options, progress and outcome bodies. |
| Conversation list | `.sidebar`, `.row` | 300px. Selected row is raised with an accent edge. |
| Conversation | `.thread`, `.message`, `.composer`, `.details` | Message actions appear on hover or keyboard focus. Below 1100px the details panel floats over the conversation. |
| Panes | `.pane`, `.tabs`, `.friend`, `.suggestions` | Friends and New message share the pane header. |

Put reusable components in `src/components/` and their styles in `src/styles/base.css`. Keep layout rules in `shell.css` (title bar, log-in, loading), `messages.css` (inbox, friends, compose) or `setup.css` (the setup window).
