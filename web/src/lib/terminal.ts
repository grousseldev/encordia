// The pure side of a Terminal's control screen (spec #72, ADR 0004): state
// labels, the WebSocket's URL, its two control messages and the reconnection
// backoff. `TerminalView` owns the `WebSocket` and xterm themselves, which
// are checked by hand.

import type { TerminalRow } from '../bindings/TerminalRow'

/** "running", "exited (code N)", or "killed": an exit with no code means a
 * signal ended the Source (`TerminalRow.exit_code`). */
export function terminalStateLabel(terminal: Pick<TerminalRow, 'state' | 'exit_code'>): string {
  if (terminal.state === 'running') return 'running'
  return terminal.exit_code === null ? 'killed' : `exited (code ${terminal.exit_code})`
}

/** The WebSocket URL of a Terminal, on the page's own host (in dev, Vite's
 * proxy forwards it to `serve`). */
export function terminalSocketUrl(
  terminalId: string,
  location: Pick<Location, 'protocol' | 'host'>,
): string {
  const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:'
  return `${scheme}//${location.host}/api/terminals/${encodeURIComponent(terminalId)}/ws`
}

/** The client's `resize` control message (a text message; input and output
 * are binary ones). */
export function resizeMessage(cols: number, rows: number): string {
  return JSON.stringify({ type: 'resize', cols, rows })
}

/** A control message from the server. Today only `exit`; `exitCode` is
 * `null` when a signal ended the Source. */
export type ControlMessage = { type: 'exit'; exitCode: number | null }

/** Reads a server text message; anything that is not a known control
 * message is `null` (ignored, like the server ignores ours). */
export function parseControlMessage(text: string): ControlMessage | null {
  let value: unknown
  try {
    value = JSON.parse(text)
  } catch {
    return null
  }
  if (typeof value !== 'object' || value === null) return null
  const message = value as { type?: unknown; exit_code?: unknown }
  if (message.type !== 'exit') return null
  return { type: 'exit', exitCode: typeof message.exit_code === 'number' ? message.exit_code : null }
}

/** Milliseconds to wait before reconnection attempt `attempt` (0 for the
 * first): doubles from half a second, capped at five seconds. */
export function reconnectDelay(attempt: number): number {
  return Math.min(500 * 2 ** attempt, 5000)
}
