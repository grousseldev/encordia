// The "Open in VS Code" link (ADR 0040, spec #491): a `vscode://file/<path>`
// URL handed to the browser, then to the OS. The server launches nothing.

/** `vscode://file/<path>`, the path encoded segment by segment with
 * `encodeURIComponent` (plus `'`, which it leaves as is), the `/` kept. */
export function vscodeUrl(path: string): string {
  const encoded = path
    .split('/')
    .map((segment) => encodeURIComponent(segment).replaceAll("'", '%27'))
    .join('/')
  return `vscode://file${encoded}`
}
