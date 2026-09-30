// The control screen's right side (spec #72): the live Agent graph of the
// Terminal's current session, with the Terminal's previous sessions listed
// above it. The graph is the session page's (`SessionGraphView`, fed by the
// session detail query that `live.ts` keeps fresh); its detail panel stays
// collapsed until an agent is selected from the graph.

import { useState } from 'react'
import { Link } from 'react-router'
import { sessionPath } from '../lib/format'
import { SessionGraphView } from './SessionGraphView'

export interface TerminalGraphPaneProps {
  /** The Terminal's Source: the Source of every session it ran. */
  source: string
  /** `null` until the Source's state file names a session. */
  currentSession: string | null
  /** Most recent first, as the API sends them. */
  previousSessions: string[]
}

const WAITING_FOR_SESSION = <p className="p-8 text-neutral-500">Waiting for session…</p>

export function TerminalGraphPane({
  source,
  currentSession,
  previousSessions,
}: TerminalGraphPaneProps) {
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <PreviousSessions source={source} sessionIds={previousSessions} />
      {currentSession === null ? (
        WAITING_FOR_SESSION
      ) : (
        // Keyed by session: the selection of the previous session's agent
        // never carries over after a `/clear`.
        <CurrentSessionGraph key={currentSession} source={source} sessionId={currentSession} />
      )}
    </div>
  )
}

function CurrentSessionGraph({ source, sessionId }: { source: string; sessionId: string }) {
  const [selectedAgentId, setSelectedAgentId] = useState<string | null>(null)
  return (
    <SessionGraphView
      source={source}
      sessionId={sessionId}
      selectedAgentId={selectedAgentId}
      onSelectAgent={setSelectedAgentId}
      detailOpen={selectedAgentId !== null}
      notFound={WAITING_FOR_SESSION}
    />
  )
}

function PreviousSessions({ source, sessionIds }: { source: string; sessionIds: string[] }) {
  if (sessionIds.length === 0) return null
  return (
    <nav
      aria-label="Previous sessions"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-neutral-200 px-4 py-2 text-sm"
    >
      <span className="text-neutral-500">Previous sessions</span>
      {sessionIds.map((sessionId) => (
        <Link
          key={sessionId}
          to={sessionPath(source, sessionId)}
          className="font-mono text-xs underline"
        >
          {sessionId}
        </Link>
      ))}
    </nav>
  )
}
