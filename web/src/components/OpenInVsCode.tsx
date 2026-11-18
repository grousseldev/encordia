// The "Open in VS Code" icon link (ADR 0040, spec #491), shown next to the
// `CopyCommand` button of a directory: the VS Code logo alone, with an "Open
// in VS Code" tooltip and accessible name. A plain `<a href>` to a
// `vscode://file/<path>` URL (`vscodeUrl`), handed to the browser, then to the
// OS: the server launches nothing. The logo is drawn in the `info` token (blue,
// like VS Code), so it follows the Theme: no hard-coded colour.

import { vscodeUrl } from '../lib/vscodeUrl'

export function OpenInVsCode({ path }: { path: string }) {
  return (
    <a
      href={vscodeUrl(path)}
      aria-label="Open in VS Code"
      title="Open in VS Code"
      className="inline-block rounded p-0.5 align-middle hover:bg-surface-2"
    >
      <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
        <path className="fill-info opacity-70" d="M11.6 1.3 6.3 6.2 3.2 3.9 2 4.5v7l1.2.6 3.1-2.3 5.3 4.9 2.4-1.1V2.4z" />
        <path className="fill-info" d="M11.6 1.3v13.4l2.4-1.1V2.4z" />
        <path className="fill-info opacity-40" d="M11.6 4.7 6.3 8l5.3 3.3z" />
      </svg>
    </a>
  )
}
