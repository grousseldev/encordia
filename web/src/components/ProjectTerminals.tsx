// The project page's "Terminals" section (spec #72): one row per Terminal
// of the project, with its Source, working directory, current session (and
// the Workflow step it runs, if any), state, a link to its control screen
// and a Close button. The list and the close request belong to the page
// around it (`ProjectPage`).

import { Link } from 'react-router'
import type { TerminalRow } from '../bindings/TerminalRow'
import { formatAgentId, sessionPath, terminalPath } from '../lib/format'
import { sourceLabel, terminalStateLabel } from '../lib/terminal'
import { WorkflowBadge } from './WorkflowBadge'

export interface ProjectTerminalsProps {
  terminals: TerminalRow[]
  onClose: (terminalId: string) => void
  /** A close is on its way. */
  closing: boolean
}

export function ProjectTerminals({ terminals, onClose, closing }: ProjectTerminalsProps) {
  if (terminals.length === 0) {
    return <p className="mt-2 text-sm text-neutral-500">No terminal open in this project.</p>
  }
  return (
    <table className="mt-2 w-full text-left text-sm">
      <thead>
        <tr className="border-b border-neutral-200 text-neutral-500">
          <th className="py-2 pr-4 font-medium">Source</th>
          <th className="py-2 pr-4 font-medium">Working directory</th>
          <th className="py-2 pr-4 font-medium">Session</th>
          <th className="py-2 pr-4 font-medium">State</th>
          <th className="py-2 font-medium" />
        </tr>
      </thead>
      <tbody>
        {terminals.map((terminal) => (
          <tr key={terminal.id} className="border-b border-neutral-100">
            <td className="py-2 pr-4">{sourceLabel(terminal.source)}</td>
            <td className="py-2 pr-4 font-mono text-xs">{terminal.cwd}</td>
            <td className="py-2 pr-4">
              {terminal.current_session === null ? (
                <span className="text-neutral-500">waiting for session</span>
              ) : (
                <Link
                  to={sessionPath(terminal.source, terminal.current_session)}
                  className="underline"
                >
                  {formatAgentId(terminal.current_session)}
                </Link>
              )}
              <WorkflowBadge workflow={terminal.workflow} />
            </td>
            <td className="py-2 pr-4">{terminalStateLabel(terminal)}</td>
            <td className="flex gap-2 py-2">
              <Link to={terminalPath(terminal.id)} className="underline">
                Open
              </Link>
              <button
                type="button"
                disabled={closing}
                onClick={() => onClose(terminal.id)}
                className="rounded border border-neutral-300 px-2 text-sm hover:bg-neutral-50 disabled:opacity-50"
              >
                Close
              </button>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}
