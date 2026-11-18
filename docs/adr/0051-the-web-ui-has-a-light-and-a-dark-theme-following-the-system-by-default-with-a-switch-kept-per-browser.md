# The web UI has a light and a dark theme, following the system by default, with a switch kept per browser

ADR 0050 chose one dark theme and no switch. Users on a light desktop, or in a bright room, asked for a light one (spec #479, milestone 11c). The semantic tokens of ADR 0050 already make a second theme a second set of values, not a change in every component.

## Decision

- **Two sets of values for the same 14 semantic colour tokens.** The dark values stay the `@theme` block's (the default, also what the page shows before any script runs). A `[data-theme="light"]` block overrides them with the light values, and a `[data-theme="dark"]` block restores the dark ones, so a dark scope can live inside a light page (the Terminal). `color-scheme` follows. A test keeps the three blocks on the same names and the dark block equal to `@theme`.
- **The applied Theme is `data-theme="light|dark"` on `<html>`**, never `system`, set before the first paint by a small inline classic script in the `<head>` of `web/index.html`. It copies the rule of the pure module (it cannot import it that early). Any failure leaves no attribute: the page is dark.
- **A Theme preference, System · Light · Dark**, kept per browser in `localStorage` under `encordia.theme` (the three values are stored as they are). Absent, corrupt or throwing storage gives System. System follows `(prefers-color-scheme: light)` live; without `matchMedia`, System is Dark.
- **One pure module** (`themeState`: key, read, write, applied Theme, next choice) and **one hook** (`useTheme`, on a module-level `useSyncExternalStore` store, no provider) give the choice and the applied Theme. No sync between open tabs.
- **The switch lives in the sidebar**, right above "Subscriptions": three icons when the sidebar is full, one button cycling System → Light → Dark when it is icons only.
- **What is outside the CSS follows the applied Theme through `useTheme`**: React Flow's `colorMode`, `prose-invert` on the Markdown, and a `chartPalette` per Theme.
- **The Terminal stays dark in both Themes**, through a `data-theme="dark"` scope on its container, read by `terminalTheme` from that container's computed style.
- **Light values** are Tailwind's slate scale for the neutrals and the 700 and 800 shades for the statuses, all WCAG AA (text 4.5:1, focus ring 3:1); `accent` is `#ea580c` in light so the focus ring keeps 3:1. `accent-from` and `accent-to` do not change, so the primary button keeps its white text. The values and their contrast ratios are in spec #479.

## Considered Options

1. Keep one dark theme (ADR 0050). Rejected: it clashes with a light desktop and cannot be changed.
2. Follow `prefers-color-scheme` only, no switch. Rejected: no way to force a Theme against the system.
3. A plain light/dark toggle. Rejected: no way back to System.
4. System · Light · Dark. **Chosen.**
5. A choice kept on the server. Rejected: it is a display setting of a browser, like the sidebar.
6. A Terminal that follows the Theme. Rejected: the Sources' interfaces choose their own colours, and xterm's default ANSI colours are unreadable on light.

## Consequences

- Two sets of contrast checks.
- `chartPalette` goes from one palette to two; React Flow and the Markdown depend on the applied Theme.
- One small inline script duplicates the Theme rule; its behaviour is covered by a jsdom test.
- Nothing changes in Rust, the API, the Archive or the bindings.
