// The Terminal control screen's tabbed panel (spec #72, spec #109, spec
// #298). Step, first and the default on a Terminal that runs a Workflow
// step or item, holds the step's deliverable and "Step done" (`step`, owned
// by the page). Usage (the default otherwise) is what the current session
// used so far and its main agent's "Context window" gauge; Diff is the
// Directory diff of the session's working tree, read through the session's
// own route, so only once the Archive holds the session, and only while the
// tab is displayed. Each tab has the panel's whole height.

import { useCallback, type ReactNode } from 'react'
import { fetchSessionBlob } from '../lib/api'
import { useDirectoryDiff } from '../lib/useDirectoryDiff'
import { terminalPanelTabs, type TerminalPanelTab } from '../lib/terminalPanelTab'
import { MainContextGauge } from './ContextGauge'
import { DirectoryDiffTab } from './DirectoryDiffTab'
import { SessionUsage } from './SessionUsage'
import { Tabs } from './Tabs'

export interface TerminalSessionPanelProps {
  source: string
  /** `null` until the Source's state file names a session. */
  sessionId: string | null
  /** The session's Source still runs: the elapsed time counts up to now. */
  running: boolean
  /** The tab shown and its change (the page keeps it in the URL, `?tab=`). */
  tab: TerminalPanelTab
  onSelectTab: (tab: TerminalPanelTab) => void
  /** The Step tab's content; `null` for a Terminal that runs no step. */
  step: ReactNode | null
}

export function TerminalSessionPanel({
  source,
  sessionId,
  running,
  tab,
  onSelectTab,
  step,
}: TerminalSessionPanelProps) {
  const shown = tab === 'step' && step === null ? 'usage' : tab
  return (
    <section className="flex min-h-0 flex-1 flex-col text-sm">
      <Tabs
        tabs={terminalPanelTabs(step !== null)}
        value={shown}
        onChange={onSelectTab}
        className="shrink-0 px-4 pt-2"
      />
      {shown === 'step' ? (
        <div className="flex min-h-0 flex-1 flex-col">{step}</div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-3">
          {shown === 'diff' ? (
            sessionId === null ? (
              <p className="mt-4 text-neutral-500">Waiting for session…</p>
            ) : (
              <TerminalDiff source={source} sessionId={sessionId} />
            )
          ) : (
            <>
              <SessionUsage source={source} sessionId={sessionId} running={running} />
              <MainContextGauge source={source} sessionId={sessionId} />
            </>
          )}
        </div>
      )}
    </section>
  )
}

/** The Diff tab's content: mounted only while the tab is displayed. */
function TerminalDiff({ source, sessionId }: { source: string; sessionId: string }) {
  const diff = useDirectoryDiff(source, sessionId, true)
  const loadBlob = useCallback(
    (sha: string) => fetchSessionBlob(source, sessionId, sha),
    [source, sessionId],
  )
  return (
    <DirectoryDiffTab
      diff={diff}
      missing="The diff shows once the session is indexed."
      loadBlob={loadBlob}
    />
  )
}
