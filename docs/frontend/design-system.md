# Desktop design system

The desktop visual baseline comes from Invid.au's public graphite kit in `/srv/invid/app/current/docs/frontend/`. Use `kit.md` for component specifications, `token-map.md` for web token names, and `typography.md` for font roles. The desktop kit implements the styles needed by the login, navigation, loading and inbox screens.

## Surface and emphasis

| Web kit role | Desktop token | Value |
| --- | --- | --- |
| Canvas and navigation | `--ui-canvas` | `#0B0B0C` |
| Sunken inputs and wells | `--ui-sunken` | `#0F0F10` |
| Cards and panels | `--ui-surface` | `#141415` |
| Hover, selection and secondary actions | `--ui-raised` | `#1B1B1D` |
| Dividers and control borders | `--ui-border`, `--ui-control-border` | `#232325`, `#2E2E31` |
| Primary, secondary and metadata text | `--ui-text`, `--ui-text-2`, `--ui-text-3` | `#F4F4F5`, `#D4D4D8`, `#8B8B91` |
| Accent, hover and links | `--ui-accent`, `--ui-accent-hover`, `--ui-accent-text` | `#F22043`, `#D01A3A`, `#FF5C78` |
| Error text | `--ui-danger-text` | `#FF8A9E` |

Change shared values in `src/styles/tokens.css`. Keep feature layouts on the web kit's 4px spacing grid. Controls use a 4px radius, panels 6px, and avatars a fully rounded shape. Default controls are 36px tall and auth controls are 44px.

## Typography and brand

Inter Variable is the UI and reading face. Saira Condensed 700 is used for uppercase headings. Desktop uses the web kit's 42px, 28px and 20px heading sizes, plus 14px body, 13px small text and 12px metadata. The inset heading bar appears on workspace page titles. The centred login heading follows the auth treatment, with the Invid mark above it and the accent on the panel edge.

Both families are bundled from the web checkout, with licence files under `src/assets/fonts/`. The Invid mark comes from the web checkout's `static/images/brand/logo.svg`. The textual desktop wordmark uses the display face. Font definitions and Unicode subsets live in `src/styles/fonts.css`.

## Component patterns

| Pattern | Desktop implementation |
| --- | --- |
| Navigation | 64px canvas bar, divider, 36px controls and raised active state. |
| Auth pane | Centred surface panel, visible labels, primary submit action, and errors next to the form. |
| Loading | A 20px accent spinner and visible status label. Reduced-motion settings stop its rotation. |
| Inbox | Split list and reader, sunken thread surface, raised active row, accent unread count and segmented filters. At 700px and below the list and thread occupy the panel one at a time. |
| Focus and empty states | Accent focus outlines, visible status text, retry controls for failed inbox requests, and keyboard focus that follows navigation and thread selection. |

When adding a component, find its public web kit counterpart first. Put reusable DOM behavior in `src/components/` and keep layout rules in the feature stylesheet until another screen needs them.
