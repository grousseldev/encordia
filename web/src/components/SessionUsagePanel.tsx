// What a session used so far, summed over its agents (cost, time elapsed,
// tokens, LLM calls, agents): `SessionUsage`, which the Terminal control
// screen's "Usage" section (`SessionUsagePanel`) and the Workflow step
// panel's Usage tab (spec #153) both render. It reads the session detail
// query, which `live.ts` refreshes on every `session-change` naming the
// session; while `running`, the elapsed time also ticks every second. The
// main agent's "Context window" gauge is not part of `SessionUsage`: the
// Terminal's section shows it right after (`MainContextGauge`), the step
// panel in its Overview tab (spec #283).

import { useEffect, useState, type ReactNode } from 'react'
import { formatDuration, formatTokens } from '../lib/format'
import { sessionUsage } from '../lib/sessionUsage'
import { useSessionDetail } from '../lib/useSessionDetail'
import { MainContextGauge } from './ContextGauge'
import { CostText } from './CostText'

export interface SessionUsageProps {
  source: string
  /** `null` until the Source's state file names a session. */
  sessionId: string | null
  /** The session's Source still runs: the elapsed time counts up to now. */
  running: boolean
}

/** The Usage fields of a session, or what stands in for them while it loads,
 * fails, or is not in the Archive yet. Shared by the Terminal's "Usage"
 * section and the Workflow step panel's Usage tab. */
export function SessionUsage({ source, sessionId, running }: SessionUsageProps) {
  const detail = useSessionDetail(source, sessionId ?? undefined)
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(new Date()), 1000)
    return () => clearInterval(timer)
  }, [running])

  if (sessionId === null || detail.data?.found === false) {
    return <p className="mt-2 text-neutral-500">Waiting for session…</p>
  }
  if (detail.isError) {
    return <p className="mt-2 text-red-600">Could not load the session. Retrying…</p>
  }
  if (detail.isPending) return <p className="mt-2 text-neutral-500">Loading…</p>
  const used = sessionUsage(detail.data.detail.session)
  const until = running ? now.toISOString() : used.endedAt
  return (
    <dl className="mt-2">
      <UsageField label="Cost" value={<CostText cost={detail.data.detail.total_cost} />} />
      <UsageField label="Elapsed" value={formatDuration(used.startedAt, until)} />
      <UsageField label="Input tokens" value={formatTokens(used.usage.input)} />
      <UsageField label="Output tokens" value={formatTokens(used.usage.output)} />
      <UsageField label="Cache read tokens" value={formatTokens(used.usage.cache_read)} />
      <UsageField label="Cache write tokens" value={formatTokens(used.usage.cache_write)} />
      <UsageField label="LLM calls" value={`${used.llmCalls}`} />
      <UsageField label="Agents" value={`${used.agents}`} />
    </dl>
  )
}

export function SessionUsagePanel(props: SessionUsageProps) {
  return (
    <details open className="shrink-0 border-b border-neutral-200 px-4 py-3 text-sm">
      <summary className="cursor-pointer font-medium">Usage</summary>
      <SessionUsage {...props} />
      <MainContextGauge source={props.source} sessionId={props.sessionId} />
    </details>
  )
}

/** One `<dt>`/`<dd>` line of a Usage `<dl>`. */
export function UsageField({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-neutral-100 py-1">
      <dt className="text-neutral-500">{label}</dt>
      <dd>{value}</dd>
    </div>
  )
}
