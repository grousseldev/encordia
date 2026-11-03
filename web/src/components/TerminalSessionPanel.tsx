// The Terminal control screen's tabbed panel (spec #72, spec #109, spec
// #298). Step, first and the default on a Terminal that runs a Workflow
// step or item, holds the step's deliverable and "Step done" (`step`, owned
// by the page). Usage (the default otherwise) is what the current session
// used so far and its main agent's "Context window" gauge; Diff is the
// Directory diff of the session's working tree, read through the session's
// own route, so only once the Archive holds the session, and only while the
// tab is displayed. On a Step terminal (the Terminal has a step link) Diff
// opens on the unit's Step diff with a Step · Branch · Uncommitted switch
// (spec #364, ADR 0039), the choice tied to the Terminal. Each tab has the
// panel's whole height.

import { useCallback, type ReactNode } from 'react'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import { fetchSessionBlob } from '../lib/api'
import { useDirectoryDiff } from '../lib/useDirectoryDiff'
import { useTerminalDiffChoice } from '../lib/useTerminalDiffChoice'
import { terminalPanelTabs, type TerminalPanelTab } from '../lib/terminalPanelTab'
import { MainContextGauge } from './ContextGauge'
import { DirectoryDiffTab } from './DirectoryDiffTab'
import { SessionUsage } from './SessionUsage'
import { StepTerminalDiff } from './StepTerminalDiff'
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
  /** The Terminal's id: the Diff tab's choice is tied to it. */
  terminalId: string
  /** The Terminal's step link; `null` for a Terminal with no step (a
   * launched session, a step's session resumed outside its Workflow). */
  workflow: SessionWorkflow | null
}

export function TerminalSessionPanel({
  source,
  sessionId,
  running,
  tab,
  onSelectTab,
  step,
  terminalId,
  workflow,
}: TerminalSessionPanelProps) {
  const [choice, onChoose] = useTerminalDiffChoice(terminalId)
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
            workflow !== null ? (
              <StepTerminalDiff
                source={source}
                sessionId={sessionId}
                workflow={workflow}
                choice={choice}
                onChoose={onChoose}
              />
            ) : sessionId === null ? (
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
