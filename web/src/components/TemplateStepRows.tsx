// The "Per step" view of the template page's Workflows tab (milestone 7c, spec
// #214): one row per step, each on its own scale (its min to its max, a flat
// row at mid-height), one point per Workflow in launch order with a gap where
// the Workflow lacks the step, and at the right of the row the step's
// failures, Retries, Takeovers and gate refusals over the Workflows shown.
// Points are styled by status, dotted lines flag a template change and a click
// on a point opens the Workflow, as in "Cost per workflow". The figures are
// `lib/templateSeries`'s.

import { useState } from 'react'
import {
  CartesianGrid,
  ComposedChart,
  Line,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import { formatTimestamp } from '../lib/format'
import {
  changeMarks,
  DEFAULT_STEP_METRIC,
  formatStepMetric,
  pointStyle,
  STEP_METRIC_OPTIONS,
  stepRows,
  type StepMetric,
  type StepRow,
} from '../lib/templateSeries'
import { Choice } from './Choice'

const ROW_HEIGHT = 80

/** A Workflow on a row: where its point falls, next to what the point and the
 * tooltip need. */
interface Datum {
  id: number
  label: string
  name: string
  status: TemplateWorkflowRow['status']
  startedAt: string
  endedAt: string | null
  templateChanged: boolean
  position: number | null
  value: number | null
}

export function TemplateStepRows({
  shown,
  onOpen,
}: {
  /** The Workflows in range, in launch order. */
  shown: TemplateWorkflowRow[]
  onOpen: (workflowId: number) => void
}) {
  const [metric, setMetric] = useState<StepMetric>(DEFAULT_STEP_METRIC)
  const rows = stepRows(shown, metric)
  const marks = new Set(changeMarks(shown))

  return (
    <section className="mt-8">
      <div className="flex flex-wrap items-baseline justify-between gap-4">
        <h2 className="text-lg font-semibold">Per step</h2>
        <div className="text-sm">
          <Choice label="Metric" options={STEP_METRIC_OPTIONS} value={metric} onChange={setMetric} />
        </div>
      </div>
      <ul className="mt-3 divide-y divide-neutral-200">
        {rows.map((row, index) => (
          <li key={row.id} className="flex items-center gap-4 py-2">
            <div className="w-40 shrink-0">
              <p className="truncate font-medium" title={row.id}>
                {row.id}
              </p>
              <p className="text-xs text-neutral-500">{scaleText(metric, row)}</p>
            </div>
            <div className="min-w-0 flex-1" style={{ height: ROW_HEIGHT }}>
              <StepChart
                metric={metric}
                row={row}
                shown={shown}
                marks={marks}
                showLabels={index === rows.length - 1}
                onOpen={onOpen}
              />
            </div>
            <Counters row={row} />
          </li>
        ))}
      </ul>
      <p className="mt-2 text-xs text-neutral-500">
        Each row is on its own scale, from its smallest to its largest value; a gap is a Workflow
        without the step or without a figure for it. Counters are over the Workflows shown.
      </p>
    </section>
  )
}

/** `min – max` of a row, or a dash when it has no figure. */
function scaleText(metric: StepMetric, row: StepRow): string {
  if (row.min === null || row.max === null) return '—'
  if (row.min === row.max) return formatStepMetric(metric, row.min)
  return `${formatStepMetric(metric, row.min)} – ${formatStepMetric(metric, row.max)}`
}

function Counters({ row }: { row: StepRow }) {
  const { failures, retries, takeovers, gateRefusals } = row.counters
  return (
    <div className="grid w-56 shrink-0 grid-cols-2 gap-x-3 text-xs text-neutral-600">
      <span>{`Failures ${failures}`}</span>
      <span>{`Retries ${retries}`}</span>
      <span>{`Takeovers ${takeovers}`}</span>
      <span>{gateRefusals === null ? 'Gate refusals not recorded' : `Gate refusals ${gateRefusals}`}</span>
    </div>
  )
}

function StepChart({
  metric,
  row,
  shown,
  marks,
  showLabels,
  onOpen,
}: {
  metric: StepMetric
  row: StepRow
  shown: TemplateWorkflowRow[]
  marks: Set<number>
  showLabels: boolean
  onOpen: (workflowId: number) => void
}) {
  const data: Datum[] = shown.map((workflow, index) => ({
    id: workflow.id,
    label: `#${workflow.id}`,
    name: workflow.name,
    status: workflow.status,
    startedAt: workflow.started_at,
    endedAt: workflow.ended_at,
    templateChanged: workflow.template_changed,
    position: row.positions[index] ?? null,
    value: row.values[index] ?? null,
  }))

  return (
    <ResponsiveContainer
      width="100%"
      height="100%"
      initialDimension={{ width: 640, height: ROW_HEIGHT }}
    >
      <ComposedChart data={data} margin={{ top: 8, right: 8, bottom: 0, left: 8 }}>
        <CartesianGrid strokeDasharray="3 3" stroke="#e5e5e5" vertical={false} />
        <XAxis dataKey="label" fontSize={11} hide={!showLabels} />
        <YAxis hide domain={[-0.1, 1.1]} />
        <Tooltip content={<StepTooltip metric={metric} />} />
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
          dataKey="position"
          stroke="#a3a3a3"
          strokeWidth={1}
          connectNulls={false}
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
                r={4}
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
  )
}

function StepTooltip({
  metric,
  active,
  payload,
}: {
  metric: StepMetric
  active?: boolean
  payload?: { payload: Datum }[]
}) {
  const datum = payload?.[0]?.payload
  if (!active || datum === undefined || datum.value === null) return null
  return (
    <div className="rounded border border-neutral-300 bg-white p-2 text-xs shadow">
      <p className="font-medium">{`${datum.name} (#${datum.id})`}</p>
      <p>{datum.status}</p>
      <p className="text-neutral-500">{`Started ${formatTimestamp(datum.startedAt)}`}</p>
      {datum.endedAt !== null && (
        <p className="text-neutral-500">{`Ended ${formatTimestamp(datum.endedAt)}`}</p>
      )}
      {datum.templateChanged && <p>Template changed</p>}
      <p className="mt-1 font-medium">{formatStepMetric(metric, datum.value)}</p>
    </div>
  )
}
