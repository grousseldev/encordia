# The web UI has one dark theme built from semantic tokens, self-hosted fonts and a PNG logo; orange is for the brand and actions, never for a status

The web UI was a light, unstyled Tailwind page: raw `neutral-*` greys, 11 px badges, a purple placeholder favicon, and status colours scattered across components (a `stopped` Workflow was orange on the Template charts and grey in its badge). A user keeps Encordia open next to their terminals all day (spec #465, milestone 11 "Visual identity"). The mockup (`docs/design/mockup/`, ticket #466) was validated visually before any React change.

## Decision

- **One dark theme, no light theme and no switch.** `color-scheme: dark` on the document.
- **Semantic tokens in one `@theme` block** of `web/src/index.css`, which Tailwind turns into utilities (`bg-surface`, `text-muted`, `border-border`…). The values are the mockup's, copied one to one: `canvas`, `surface`, `surface-2`, `border`, `text`, `muted`, `subtle` (decorative only, it fails AA), `accent` and `accent-to` (the brand gradient), `accent-from` (the start of the primary button's gradient, so its white text stays AA), and `success`, `warning`, `error`, `info` (light variants readable as text on dark). The old `:root` variables `--success`, `--warning` and `--error` and the `bg-(--success)` classes are replaced by them; `gaugeColors` keeps its shape and level names.
- **Self-hosted fonts.** `@fontsource/dm-sans` (400, 500, 700) and `@fontsource/space-grotesk` (500, 600, 700), latin subset, woff2, bundled by Vite into `web/dist`, which `rust-embed` already embeds. `--font-sans` is DM Sans, `--font-display` Space Grotesk (headings and standalone figures); the mono stack is untouched. Body text is 14 px, no text under 12 px. No external request, ever.
- **A PNG logo.** The optimised variants of `docs/design/` (16, 32, 64, 256 px) are copied to `web/public/`: the favicon is a 16 and a 32 px PNG `<link rel="icon">`, and `favicon.svg` (purple) is deleted. The name is "Encordia" everywhere.
- **`statusTone`** (ticket #469) is the only table from a status (the seven `StepStatus` and `WorkflowStatus` words) to a tone (`info`, `success`, `warning`, `error`, `muted`) and a fill (`tint`, `outline`, `solid`): `running` info, `done` success, `waiting` warning, `failed` error, `pending` muted tint, `stopped` muted outline, `cancelled` muted solid. `StatusBadge`, the Workflow graph nodes and the Template charts' points all use it.
- **Orange is reserved for the brand and actions** (the gradient, the primary button, the focus ring). `Tone` has no accent value; red is a status only through `failed` (and destructive confirmations).

## Considered Options

1. Keep Tailwind's `neutral-*` and add a `dark:` variant for a light and a dark theme. Rejected: two themes double every contrast check for a tool used next to a terminal; nobody asked for a light one.
2. Fonts from a CDN (Google Fonts). Rejected: Encordia is local and must look the same offline or behind a firewall, with no call to a third party.
3. An SVG logo. Rejected: the logo is a raster illustration; a redrawn pictogram is only a fallback if the 16 and 32 px favicon is illegible (open point of milestone 11).
4. Status colours chosen per component. Rejected: it is how `stopped` became orange in one place and grey in another.
5. **Chosen**: one dark theme, semantic tokens, fonts bundled by Vite, PNG logo, one `statusTone` table.

## Consequences

- Nothing changes in Rust, the API, the Archive or the bindings: the change stays in `web/` and docs.
- No light theme. Adding one later means a second set of token values, not a change in the components.
- The web bundle grows by six woff2 files, served by the existing `rust-embed` fallback.
- At the end of milestone 11, no `neutral-*` class and no hard-coded colour remain outside the stylesheet and `chartPalette`.
