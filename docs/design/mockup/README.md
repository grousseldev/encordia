# Visual identity mockup

Static HTML and CSS mockup of Encordia's dark theme (milestone 11a, spec #465).
Fictional data only. It is a design reference, not part of the app.

## Open it

Double-click `index.html` (or open it in any browser). No build, no package,
no network: the fonts (`fonts/`, DM Sans and Space Grotesk, latin woff2) and
the logo (`../encordia-logo*.png`) are local files.

- `index.html` links every page: Home, project Overview, Workflow, Terminal,
  Usage and Context window, Session and the component sheet.
- `styles.css` holds every CSS variable (colours, gradient stops, radii, font
  stacks), named after the web tokens (`--color-surface`, `--color-accent`...).
- The sidebar collapses with its toggle (the only script) and switches to icons
  by itself between 800 and 1024 px.

## Frozen

The mockup is frozen once the maintainer validates it: it is never kept in sync
with the app. The web UI copies the values of `styles.css`; after that, the
web stylesheet is the source of truth.
