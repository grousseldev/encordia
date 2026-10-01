// The control screen's sessions (spec #72): a link to the session page of
// the Terminal's current session, where its Agent graph lives, and the
// Terminal's previous sessions (after a `/clear`), most recent first.
// Nothing while the Terminal has neither (its "Usage" section says it waits
// for the session).

import { Link } from 'react-router'
import { sessionPath } from '../lib/format'

export interface TerminalSessionsProps {
  /** The Terminal's Source: the Source of every session it ran. */
  source: string
  /** `null` until the Source's state file names a session. */
  currentSession: string | null
  /** Most recent first, as the API sends them. */
  previousSessions: string[]
}

export function TerminalSessions({
  source,
  currentSession,
  previousSessions,
}: TerminalSessionsProps) {
  if (currentSession === null && previousSessions.length === 0) return null
  return (
    <nav
      aria-label="Sessions"
      className="flex shrink-0 flex-col gap-1 border-b border-neutral-200 px-4 py-3 text-sm"
    >
      {currentSession !== null && (
        <Link to={sessionPath(source, currentSession)} className="underline">
          Open session (Agent graph)
        </Link>
      )}
      {previousSessions.length > 0 && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <span className="text-neutral-500">Previous sessions</span>
          {previousSessions.map((sessionId) => (
            <Link
              key={sessionId}
              to={sessionPath(source, sessionId)}
              className="font-mono text-xs underline"
            >
              {sessionId}
            </Link>
          ))}
        </div>
      )}
    </nav>
  )
}
