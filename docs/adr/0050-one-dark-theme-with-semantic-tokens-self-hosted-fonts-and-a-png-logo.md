# The web UI has one dark theme built from semantic tokens, self-hosted fonts and a PNG logo; orange is for the brand and actions, never for a status

The web UI was a light, unstyled Tailwind page: raw `neutral-*` greys, 11 px badges, a purple placeholder favicon, and status colours scattered across components (a `stopped` Workflow was orange on the Template charts and grey in its badge). A user keeps Encordia open next to their terminals all day (spec #465, milestone 11 "Visual identity"). The mockup (`docs/design/mockup/`, ticket #466) was validated visually before any React change.

## Decision

- **One dark theme, no light theme and no switch.** `color-scheme: dark` on the document. Superseded in part by ADR 0051.
- **Semantic tokens in one `@theme` block** of `web/src/index.css`, which Tailwind turns into utilities (`bg-surface`, `text-muted`, `border-border`…). The values are the mockup's, copied one to one: `canvas`, `surface`, `surface-2`, `border`, `text`, `muted`, `pale` (a lighter grey, the `stopped` status), `subtle` (decorative only, it fails AA), `accent` and `accent-to` (the brand gradient), `accent-from` (the start of the primary button's gradient, so its white text stays AA), and `success`, `warning`, `error`, `info` (light variants readable as text on dark). The old `:root` variables `--success`, `--warning` and `--error` and the `bg-(--success)` classes are replaced by them; `gaugeColors` keeps its shape and level names.
- **Self-hosted fonts.** `@fontsource/dm-sans` (400, 500, 700) and `@fontsource/space-grotesk` (500, 600, 700), latin subset, woff2, bundled by Vite into `web/dist`, which `rust-embed` already embeds. `--font-sans` is DM Sans, `--font-display` Space Grotesk (headings and standalone figures); the mono stack is untouched. Body text is 14 px, no text under 12 px. No external request, ever.
- **A PNG logo.** The optimised variants of `docs/design/` (16, 32, 64, 256 px) are copied to `web/public/`: the favicon is a 16 and a 32 px PNG `<link rel="icon">`, and `favicon.svg` (purple) is deleted. The name is "Encordia" everywhere.
- **`statusTone`** (ticket #469) is the only table from a status (the seven `StepStatus` and `WorkflowStatus` words) to a tone (`info`, `success`, `warning`, `error`, `muted`, `pale`) and a fill (`tint`, `outline`, `solid`): `running` info, `done` success, `waiting` warning, `failed` error, `pending` muted tint, `stopped` pale outline (`pale` is a light grey token, `#cbd5e1` in the dark theme and `#64748b` in the light one, lighter than `muted` so a stopped point differs from a cancelled one on the Template charts), `cancelled` muted solid. `StatusBadge`, the Workflow graph nodes and the Template charts' points all use it.
- **Orange is reserved for the brand and actions** (the gradient, the primary button, the focus ring). `Tone` has no accent value; red is a status only through `failed` (and destructive confirmations).

## Considered Options

Theme:

1. Dark only. **Chosen.**
2. Dark and light, following `prefers-color-scheme` (`neutral-*` plus a `dark:` variant). Rejected: two themes double every contrast check for a tool used next to a terminal, and nobody asked for a light one.
3. A manual theme switch. Rejected: it adds a control and a stored setting for a choice nobody asked to make.

Fonts:

1. Google Fonts from a CDN. Rejected: Encordia is local and must look the same offline or behind a firewall, with no call to a third party.
2. Self-hosted, bundled by Vite. **Chosen.**
3. System fonts only. Rejected: the brand's look (DM Sans, Space Grotesk) would differ from one machine to the next.

Logo:

1. A PNG everywhere. **Chosen.**
2. A PNG plus a simplified SVG pictogram. Rejected for now: the logo is a raster illustration, and a redrawn pictogram is only a fallback if the 16 and 32 px favicon is illegible (open point of milestone 11).

Colours:

1. Semantic tokens in `@theme`. **Chosen.**
2. A redefined `neutral` palette. Rejected: the class names would keep saying "neutral" while meaning surface, border or text, and a status colour would stay a palette colour with no meaning.
3. Status colours chosen per component. Rejected: it is how `stopped` became orange in one place and grey in another. One `statusTone` table replaces it.

## Consequences

- Nothing changes in Rust, the API, the Archive or the bindings: the change stays in `web/` and docs.
- One theme to maintain: one set of contrast checks and one set of token values.
- No light theme. Adding one later means a second set of token values, not a change in the components.
- The web bundle grows by six woff2 files, served by the existing `rust-embed` fallback.
- At the end of milestone 11, no `neutral-*` class and no hard-coded colour remain outside the stylesheet and `chartPalette`.
