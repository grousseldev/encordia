// The pure side of a Terminal's control screen (spec #72, ADR 0004): state
// labels, the WebSocket's URL, its two control messages and the reconnection
// backoff. `TerminalView` owns the `WebSocket` and xterm themselves, which
// are checked by hand.

import type { ITheme } from '@xterm/xterm'
import type { SessionRow } from '../bindings/SessionRow'
import type { TerminalRow } from '../bindings/TerminalRow'

/** A Source a Terminal can run: the value of `TerminalRow.source` and of
 * the launch body's `source`. */
export type TerminalSource = TerminalRow['source']

/** The Sources the launch form offers, in the order it lists them. */
export const TERMINAL_SOURCES: { value: TerminalSource; label: string }[] = [
  { value: 'claude-code', label: 'Claude Code' },
  { value: 'omp', label: 'oh-my-pi' },
  { value: 'opencode', label: 'OpenCode' },
]

/** The display name of every Source, under each name the API gives it (the
 * session routes say `omp`, the session's own `source` says `oh-my-pi`). */
const SOURCE_LABELS: Record<string, string> = {
  ...Object.fromEntries(TERMINAL_SOURCES.map((entry) => [entry.value, entry.label])),
  'oh-my-pi': 'oh-my-pi',
  // Observed only: a Terminal cannot run it yet, so it is not in TERMINAL_SOURCES.
  copilot: 'Copilot CLI',
}

/** A Source's display name, used wherever a Source is shown; a Source this
 * build does not know is shown as it is. */
export function sourceLabel(source: string): string {
  return SOURCE_LABELS[source] ?? source
}

/** Whether a Terminal can run `source`: only those can launch or resume. */
export function isTerminalSource(source: string): source is TerminalSource {
  return TERMINAL_SOURCES.some((entry) => entry.value === source)
}

/** The launch form's model suggestions for `source`: the distinct main-agent
 * models of the Archive's sessions of that Source, in the order of `rows`
 * (the session list's, most recent first). OpenCode names a model
 * `provider/model` and refuses a bare one, so its suggestions join the main
 * agent's provider and model, and a row missing either gives none. */
export function modelSuggestions(
  rows: Pick<SessionRow, 'source' | 'main_agent_model' | 'main_agent_provider'>[],
  source: TerminalSource,
): string[] {
  const models = rows
    .filter((row) => row.source === source)
    .flatMap((row) => {
      if (row.main_agent_model === null) return []
      if (source !== 'opencode') return [row.main_agent_model]
      return row.main_agent_provider === null
        ? []
        : [`${row.main_agent_provider}/${row.main_agent_model}`]
    })
  return [...new Set(models)]
}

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
  return {
    type: 'exit',
    exitCode: typeof message.exit_code === 'number' ? message.exit_code : null,
  }
}

/** Milliseconds to wait before reconnection attempt `attempt` (0 for the
 * first): doubles from half a second, capped at five seconds. */
export function reconnectDelay(attempt: number): number {
  return Math.min(500 * 2 ** attempt, 5000)
}

/** The Terminal a session's page links to: a running one of the session's
 * project whose current session is this one. An exited Terminal, another
 * Source's and a previous session do not count. */
export function runningTerminalFor(
  terminals: TerminalRow[],
  source: string,
  sessionId: string,
): TerminalRow | undefined {
  return terminals.find(
    (terminal) =>
      terminal.state === 'running' &&
      terminal.source === source &&
      terminal.current_session === sessionId,
  )
}

/** The xterm theme taken from the colour tokens (ADR 0050): `read` gives a
 * CSS variable's computed value, read on the Terminal's dark scope (ADR 0051). The 16 ANSI colours stay xterm's defaults,
 * and a missing token leaves its xterm default. */
export function terminalTheme(read: (name: string) => string): ITheme {
  const background = read('--color-canvas').trim()
  const foreground = read('--color-text').trim()
  const accent = read('--color-accent').trim()
  const theme: ITheme = {}
  if (background !== '') {
    theme.background = background
    theme.cursorAccent = background
  }
  if (foreground !== '') theme.foreground = foreground
  if (accent !== '') {
    theme.cursor = accent
    theme.selectionBackground = `${accent}66`
  }
  return theme
}
