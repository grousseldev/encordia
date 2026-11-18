// The header of the `/terminals/{terminalId}` screen (spec #72): the link back
// to the project, the Source, the working directory, the "Copy cd command"
// button (the Directory command of `terminal.cwd`, spec #437, whatever the
// state), the state, then the Close error and the Close button.

import { Link } from 'react-router'
import type { TerminalRow } from '../bindings/TerminalRow'
import { cdCommand } from '../lib/cdCommand'
import { projectPath } from '../lib/format'
import { sourceLabel, terminalStateLabel } from '../lib/terminal'
import { CopyCommand } from './CopyCommand'
import { OpenInVsCode } from './OpenInVsCode'

export interface TerminalHeaderProps {
  terminal: TerminalRow
  /** The Close request: on its way, whether it failed, and the click. */
  close: { pending: boolean; error: boolean; onClose: () => void }
}

export function TerminalHeader({ terminal, close }: TerminalHeaderProps) {
  return (
    <header className="flex shrink-0 items-center gap-4 border-b border-border px-4 py-2">
      <Link to={projectPath(terminal.project_id)} className="text-sm underline">
        ← Project
      </Link>
      <span className="text-sm">{sourceLabel(terminal.source)}</span>
      <span className="min-w-0 truncate text-sm text-muted" title={terminal.cwd}>
        {terminal.cwd}
      </span>
      <span className="inline-flex shrink-0 items-center gap-1">
        <CopyCommand command={cdCommand(terminal.cwd)} label="Copy cd command" />
        <OpenInVsCode path={terminal.cwd} />
      </span>
      <span className="text-sm font-medium">{terminalStateLabel(terminal)}</span>
      {close.error && <span className="text-sm text-error">Could not close. Try again.</span>}
      <button
        type="button"
        disabled={close.pending}
        onClick={close.onClose}
        className="ml-auto shrink-0 btn-secondary px-3 py-1 text-sm disabled:opacity-50"
      >
        Close
      </button>
    </header>
  )
}
