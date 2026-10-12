// The template page's Workflows tab (milestone 7c, spec #214): the template's
// Workflows in launch order, charted as "Cost per workflow", bars stacked by
// step, model or token kind on one common scale. Each Workflow's total is a
// point styled by its status (done plain, failed red, stopped orange, the one
// in progress hollow), a dotted line flags a Workflow whose frozen template
// differs from the previous one's, and a click on a bar or a point opens the
// Workflow. The read belongs to the page around it (`TemplatePage`); `null`
// is a first read not answered yet. The figures are `lib/templateSeries`'s.

import { useState } from 'react'
import {
  Bar,
  CartesianGrid,
  ComposedChart,
  Legend,
  Line,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import { PALETTE, usd } from '../lib/chartPalette'
import { formatTimestamp, plural } from '../lib/format'
import {
  changeMarks,
  COST_STACKINGS,
  costChart,
  DEFAULT_RANGE,
  inRange,
  pointStyle,
  RANGES,
  type CostBar,
  type CostStacking,
  type Range,
} from '../lib/templateSeries'
import { Choice } from './Choice'

export interface TemplateWorkflowsTabProps {
  /** The template's Workflows in launch order; `null` until the first read. */
  rows: TemplateWorkflowRow[] | null
  /** Why the route could not be read, if it could not. */
  error: string | null
  /** Opens the Workflow `id`. */
  onOpen: (workflowId: number) => void
}

const CHART_HEIGHT = 300

/** A Workflow of the chart: its bar's values by series, next to what the
 * point and the tooltip need. */
interface Datum extends CostBar {
  label: string
}

export function TemplateWorkflowsTab({ rows, error, onOpen }: TemplateWorkflowsTabProps) {
  const [range, setRange] = useState<Range>(DEFAULT_RANGE)
  const [stacking, setStacking] = useState<CostStacking>('step')
  if (error !== null) return <p className="mt-4 text-sm text-red-600">{error}</p>
  if (rows === null) return <p className="mt-4 text-sm text-neutral-500">Reading workflows…</p>
  if (rows.length === 0) {
    return (
      <p className="mt-4 text-sm text-neutral-500">
        No workflow of this template yet. Run it to start its series.
      </p>
    )
  }

  const shown = inRange(rows, range)
  const chart = costChart(shown, stacking)
  const data: Datum[] = chart.bars.map((bar) => ({ ...bar, ...bar.values, label: `#${bar.id}` }))
  const marks = new Set(changeMarks(shown))
  const unknownCalls = chart.bars.reduce((sum, bar) => sum + bar.unknownCalls, 0)

  return (
    <section className="mt-4">
      <div className="flex flex-wrap items-baseline justify-between gap-4">
        <h2 className="text-lg font-semibold">Cost per workflow</h2>
        <div className="flex gap-4 text-sm">
          <Choice label="Range" options={RANGES} value={range} onChange={setRange} />
          <Choice label="Stack by" options={COST_STACKINGS} value={stacking} onChange={setStacking} />
        </div>
      </div>
      <div className="mt-3" style={{ height: CHART_HEIGHT }}>
        <ResponsiveContainer
          width="100%"
          height="100%"
          initialDimension={{ width: 640, height: CHART_HEIGHT }}
        >
          <ComposedChart data={data} margin={{ top: 8, right: 8, bottom: 0, left: 0 }}>
            <CartesianGrid strokeDasharray="3 3" stroke="#e5e5e5" />
            <XAxis dataKey="label" fontSize={11} />
            <YAxis width={56} tickFormatter={usd} fontSize={11} />
            <Tooltip content={<WorkflowTooltip />} />
            <Legend />
            {chart.series.map((series, index) => (
              <Bar
                key={series.key}
                dataKey={series.key}
                name={series.label}
                stackId="cost"
                fill={PALETTE[index % PALETTE.length]}
                cursor="pointer"
                onClick={(entry: { payload?: Datum }) => {
                  if (entry.payload !== undefined) onOpen(entry.payload.id)
                }}
                isAnimationActive={false}
              />
            ))}
            {data
              .filter((datum) => marks.has(datum.id))
              .map((datum) => (
                <ReferenceLine
                  key={datum.id}
                  x={datum.label}
                  stroke="#737373"
                  strokeDasharray="2 3"
                  ifOverflow="extendDomain"
                />
              ))}
            <Line
              dataKey="total"
              name="Workflow"
              legendType="none"
              stroke="none"
              dot={(props) => {
                const { key, cx, cy } = props
                const payload = props.payload as Datum | undefined
                if (cx === undefined || cy === undefined || payload === undefined) {
                  return <g key={key} />
                }
                const style = pointStyle(payload.status)
                return (
                  <circle
                    key={key}
                    cx={cx}
                    cy={cy}
                    r={5}
                    fill={style.hollow ? '#ffffff' : style.color}
                    stroke={style.color}
                    strokeWidth={2}
                    cursor="pointer"
                    onClick={() => onOpen(payload.id)}
                  />
                )
              }}
              activeDot={false}
              isAnimationActive={false}
            />
          </ComposedChart>
        </ResponsiveContainer>
      </div>
      <p className="mt-2 text-xs text-neutral-500">
        Point: filled when done, red when failed, orange when stopped, hollow while in progress. A
        dotted line marks a Workflow whose template differs from the previous one's. Click a bar or
        a point to open the Workflow.
      </p>
      {unknownCalls > 0 && (
        <p className="mt-2 text-sm text-neutral-500">
          {`${plural(unknownCalls, 'LLM call')} of a model the price table does not know ${unknownCalls === 1 ? 'is' : 'are'} missing from these figures.`}
        </p>
      )}
    </section>
  )
}

/** The tooltip of a Workflow: its name, status and dates, then the figures
 * of the stack. */
function WorkflowTooltip({
  active,
  payload,
}: {
  active?: boolean
  payload?: { payload: Datum; name?: string; value?: number | string | null; color?: string }[]
}) {
  const datum = payload?.[0]?.payload
  if (!active || datum === undefined) return null
  return (
    <div className="rounded border border-neutral-300 bg-white p-2 text-xs shadow">
      <p className="font-medium">{`${datum.name} (#${datum.id})`}</p>
      <p>{datum.status}</p>
      <p className="text-neutral-500">{`Started ${formatTimestamp(datum.startedAt)}`}</p>
      {datum.endedAt !== null && (
        <p className="text-neutral-500">{`Ended ${formatTimestamp(datum.endedAt)}`}</p>
      )}
      {datum.templateChanged && <p>Template changed</p>}
      {payload
        ?.filter((entry) => entry.name !== 'Workflow' && typeof entry.value === 'number')
        .map((entry) => (
          <p key={entry.name} style={{ color: entry.color }}>
            {`${entry.name}: ${usd(Number(entry.value))}`}
          </p>
        ))}
      <p className="mt-1 font-medium">
        {datum.total === null ? 'Total unknown' : `Total ${usd(datum.total)}`}
      </p>
    </div>
  )
}
