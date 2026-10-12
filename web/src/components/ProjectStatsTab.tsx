// The project page's Stats tab (milestone 7c, spec #214): the cost of all
// the project's sessions over time, per day, week or month in the browser's
// local time, as stacked bars: in or outside a Workflow, or, by choice, by
// model or by token kind. The read belongs to the page around it
// (`ProjectPage`); `null` is a first read not answered yet. The grouping is
// `lib/costPeriods`'s.

import { useState } from 'react'
import { Bar, BarChart, CartesianGrid, Legend, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'
import type { CostPoint } from '../bindings/CostPoint'
import {
  groupCostPoints,
  PERIODS,
  STACKINGS,
  type Period,
  type Stacking,
} from '../lib/costPeriods'
import { plural } from '../lib/format'

export interface ProjectStatsTabProps {
  /** The project's cost points; `null` until the first read. */
  points: CostPoint[] | null
  /** Why the route could not be read, if it could not. */
  error: string | null
}

const CHART_HEIGHT = 280

/** The bars' colors, in series order; the Workflow stacking has its own. */
const PALETTE = [
  '#2563eb',
  '#d97706',
  '#16a34a',
  '#9333ea',
  '#dc2626',
  '#0891b2',
  '#ca8a04',
  '#db2777',
  '#4b5563',
]
const WORKFLOW_COLORS = ['#2563eb', '#a3a3a3']

function usd(value: number): string {
  return `$${value.toFixed(4)}`
}

export function ProjectStatsTab({ points, error }: ProjectStatsTabProps) {
  const [period, setPeriod] = useState<Period>('day')
  const [stacking, setStacking] = useState<Stacking>('workflow')
  if (error !== null) return <p className="mt-4 text-sm text-red-600">{error}</p>
  if (points === null) return <p className="mt-4 text-sm text-neutral-500">Reading stats…</p>

  const chart = groupCostPoints(points, period, stacking)
  const colors = stacking === 'workflow' ? WORKFLOW_COLORS : PALETTE
  const unknownCalls = chart.periods.reduce((sum, entry) => sum + entry.unknownCalls, 0)
  const data = chart.periods.map((entry) => ({ period: entry.key, ...entry.values }))
  return (
    <section className="mt-4">
      <div className="flex flex-wrap items-baseline justify-between gap-4">
        <h2 className="text-lg font-semibold">Cost over time</h2>
        <div className="flex gap-4 text-sm">
          <Choice label="Period" options={PERIODS} value={period} onChange={setPeriod} />
          <Choice label="Stack by" options={STACKINGS} value={stacking} onChange={setStacking} />
        </div>
      </div>
      {chart.periods.length === 0 ? (
        <p className="mt-3 text-sm text-neutral-500">No LLM call in this project yet.</p>
      ) : (
        <div className="mt-3" style={{ height: CHART_HEIGHT }}>
          <ResponsiveContainer
            width="100%"
            height="100%"
            initialDimension={{ width: 640, height: CHART_HEIGHT }}
          >
            <BarChart data={data} margin={{ top: 4, right: 8, bottom: 0, left: 0 }}>
              <CartesianGrid strokeDasharray="3 3" stroke="#e5e5e5" />
              <XAxis dataKey="period" fontSize={11} />
              <YAxis width={56} tickFormatter={usd} fontSize={11} />
              <Tooltip formatter={(value, name) => [usd(Number(value)), name]} />
              <Legend />
              {chart.series.map((series, index) => (
                <Bar
                  key={series.key}
                  dataKey={series.key}
                  name={series.label}
                  stackId="cost"
                  fill={colors[index % colors.length]}
                  isAnimationActive={false}
                />
              ))}
            </BarChart>
          </ResponsiveContainer>
        </div>
      )}
      {unknownCalls > 0 && (
        <p className="mt-2 text-sm text-neutral-500">
          {`${plural(unknownCalls, 'LLM call')} of a model the price table does not know ${unknownCalls === 1 ? 'is' : 'are'} missing from these figures.`}
        </p>
      )}
    </section>
  )
}

/** A row of exclusive buttons. */
function Choice<T extends string>({
  label,
  options,
  value,
  onChange,
}: {
  label: string
  options: [T, string][]
  value: T
  onChange: (value: T) => void
}) {
  return (
    <div role="group" aria-label={label} className="flex items-center gap-1">
      <span className="text-neutral-500">{label}</span>
      {options.map(([option, text]) => (
        <button
          key={option}
          type="button"
          aria-pressed={value === option}
          onClick={() => onChange(option)}
          className={`rounded border px-2 py-0.5 ${
            value === option
              ? 'border-neutral-900 bg-neutral-900 text-white'
              : 'border-neutral-300 hover:bg-neutral-50'
          }`}
        >
          {text}
        </button>
      ))}
    </div>
  )
}
