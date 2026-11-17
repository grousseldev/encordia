// The context curve of a step's or item's Usage tab (milestone 7c, spec
// #214): one point per LLM call with a Context size, the Context window as
// a line and each compaction as a vertical line, for the main agent or a
// subagent of the unit's current session, with the unit's Peak context size
// and the main agent's number of compactions. It reads the session detail
// query, which `live.ts` refreshes on every `session-change`.

import { useState } from 'react'
import {
  CartesianGrid,
  Line,
  LineChart,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts'
import { contextCurve, curveAgents } from '../lib/contextCurve'
import { formatTokens } from '../lib/format'
import { mainAgent } from '../lib/mainAgent'
import { useSessionDetail } from '../lib/useSessionDetail'
import { UsageField } from './SessionUsage'

export interface ContextCurveProps {
  source: string
  sessionId: string
  /** The Peak context size of the unit (`UnitStats.peak_context`): all its
   * sessions, not only the one drawn. */
  peakContext: number | null
}

const CHART_HEIGHT = 160

/** Nothing until the session detail is loaded: `SessionUsage` above says
 * what is missing. */
export function ContextCurve({ source, sessionId, peakContext }: ContextCurveProps) {
  const detail = useSessionDetail(source, sessionId)
  const [selected, setSelected] = useState<string | null>(null)
  if (detail.data?.found !== true) return null
  const { session, agent_stats: stats } = detail.data.detail
  const agents = curveAgents(session)
  const main = mainAgent(session)
  const agentId = agents.find((agent) => agent.id === selected)?.id ?? main?.id ?? null
  const curve = contextCurve(agentId === null ? undefined : stats[agentId])
  const compactions = main === undefined ? 0 : (stats[main.id]?.compactions ?? 0)
  const times = [...curve.points.map((point) => point.at), ...curve.marks]
  return (
    <div className="mt-4">
      <dl>
        <UsageField label="Peak context size" value={peakContext === null ? '—' : formatTokens(peakContext)} />
        <UsageField label="Compactions" value={`${compactions}`} />
      </dl>
      <div className="mt-3 flex items-baseline justify-between gap-2">
        <h3 className="font-medium">Context curve</h3>
        <select
          aria-label="Agent"
          value={agentId ?? ''}
          onChange={(event) => setSelected(event.target.value)}
          className="rounded border border-border bg-surface-2 px-1 py-0.5 text-text"
        >
          {agents.map((agent) => (
            <option key={agent.id} value={agent.id}>
              {agent.label}
            </option>
          ))}
        </select>
      </div>
      {curve.points.length === 0 ? (
        <p className="mt-2 text-muted">No LLM call with a context size yet.</p>
      ) : (
        <div className="mt-2" style={{ height: CHART_HEIGHT }}>
          <ResponsiveContainer width="100%" height="100%" initialDimension={{ width: 320, height: CHART_HEIGHT }}>
            <LineChart data={curve.points} margin={{ top: 4, right: 8, bottom: 0, left: 0 }}>
              <CartesianGrid strokeDasharray="3 3" stroke="var(--color-border)" />
              <XAxis
                dataKey="at"
                type="number"
                scale="time"
                domain={[Math.min(...times), Math.max(...times)]}
                tickFormatter={(at: number) => new Date(at).toLocaleTimeString()}
                fontSize={12} tick={{ fill: 'var(--color-muted)' }}
              />
              <YAxis width={44} tickFormatter={formatTokens} fontSize={12} tick={{ fill: 'var(--color-muted)' }} />
              <Tooltip
                contentStyle={{
                  background: 'var(--color-surface-2)',
                  border: '1px solid var(--color-border)',
                  color: 'var(--color-text)',
                }}
                labelFormatter={(at) => new Date(Number(at)).toLocaleTimeString()}
                formatter={(value, name) => [formatTokens(Number(value)), name]}
              />
              <Line
                name="Context window"
                dataKey="window"
                type="stepAfter"
                stroke="var(--color-error)"
                strokeDasharray="4 4"
                dot={false}
                isAnimationActive={false}
              />
              {curve.marks.map((at) => (
                <ReferenceLine key={at} x={at} stroke="var(--color-warning)" strokeDasharray="2 2" />
              ))}
              <Line
                name="Context size"
                dataKey="tokens"
                stroke="var(--color-info)"
                dot={{ r: 2 }}
                isAnimationActive={false}
              />
            </LineChart>
          </ResponsiveContainer>
        </div>
      )}
    </div>
  )
}
