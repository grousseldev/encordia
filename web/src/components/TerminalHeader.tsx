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

export interface TerminalHeaderProps {
  terminal: TerminalRow
  /** The Close request is in progress. */
  closing: boolean
  /** The Close request failed. */
  closeError: boolean
  onClose: () => void
}

export function TerminalHeader({ terminal, closing, closeError, onClose }: TerminalHeaderProps) {
  return (
    <header className="flex shrink-0 items-center gap-4 border-b border-neutral-200 px-4 py-2">
      <Link to={projectPath(terminal.project_id)} className="text-sm underline">
        ← Project
      </Link>
      <span className="text-sm">{sourceLabel(terminal.source)}</span>
      <span className="min-w-0 truncate text-sm text-neutral-500" title={terminal.cwd}>
        {terminal.cwd}
      </span>
      <span className="shrink-0">
        <CopyCommand command={cdCommand(terminal.cwd)} label="Copy cd command" />
      </span>
      <span className="text-sm font-medium">{terminalStateLabel(terminal)}</span>
      {closeError && <span className="text-sm text-red-600">Could not close. Try again.</span>}
      <button
        type="button"
        disabled={closing}
        onClick={onClose}
        className="ml-auto shrink-0 rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
      >
        Close
      </button>
    </header>
  )
}
