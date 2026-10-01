// The Terminal control screen's "Usage" section: what the Terminal's current
// session used so far, summed over its agents (cost, time elapsed, tokens,
// LLM calls, agents). It reads the session detail query, which `live.ts`
// refreshes on every `session-change` naming the session; while the
// Terminal runs, the elapsed time also ticks every second.

import { useEffect, useState } from 'react'
import { formatCost, formatDuration, formatTokens } from '../lib/format'
import { sessionUsage } from '../lib/sessionUsage'
import { useSessionDetail } from '../lib/useSessionDetail'

export interface SessionUsagePanelProps {
  source: string
  /** `null` until the Source's state file names a session. */
  sessionId: string | null
  /** The Terminal's Source still runs: the elapsed time counts up to now. */
  running: boolean
}

export function SessionUsagePanel({ source, sessionId, running }: SessionUsagePanelProps) {
  const detail = useSessionDetail(source, sessionId ?? undefined)
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(new Date()), 1000)
    return () => clearInterval(timer)
  }, [running])

  let body
  if (sessionId === null || detail.data?.found === false) {
    body = <p className="mt-2 text-neutral-500">Waiting for session…</p>
  } else if (detail.isError) {
    body = <p className="mt-2 text-red-600">Could not load the session. Retrying…</p>
  } else if (detail.isPending) {
    body = <p className="mt-2 text-neutral-500">Loading…</p>
  } else {
    const used = sessionUsage(detail.data.detail.session)
    const until = running ? now.toISOString() : used.endedAt
    body = (
      <dl className="mt-2">
        <Field label="Cost" value={formatCost(detail.data.detail.total_cost)} />
        <Field label="Elapsed" value={formatDuration(used.startedAt, until)} />
        <Field label="Input tokens" value={formatTokens(used.usage.input)} />
        <Field label="Output tokens" value={formatTokens(used.usage.output)} />
        <Field label="Cache read tokens" value={formatTokens(used.usage.cache_read)} />
        <Field label="Cache write tokens" value={formatTokens(used.usage.cache_write)} />
        <Field label="LLM calls" value={`${used.llmCalls}`} />
        <Field label="Agents" value={`${used.agents}`} />
      </dl>
    )
  }

  return (
    <details open className="shrink-0 border-b border-neutral-200 px-4 py-3 text-sm">
      <summary className="cursor-pointer font-medium">Usage</summary>
      {body}
    </details>
  )
}

function Field({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-neutral-100 py-1">
      <dt className="text-neutral-500">{label}</dt>
      <dd>{value}</dd>
    </div>
  )
}
