// The "Per step" view of the template page's Workflows tab (milestone 7c, spec
// #214): one row per step, each on its own scale (its min to its max, a flat
// row at mid-height), one point per Workflow in launch order with a gap where
// the Workflow lacks the step, and at the right of the row the step's
// failures, Retries, Takeovers, gate refusals and Conflict resolutions over the
// Workflows shown.
// Points are styled by status, dotted lines flag a template change and a click
// on a point opens the Workflow, as in "Cost per workflow". The figures are
// `lib/templateSeries`'s.

import { useState } from 'react'
import { CartesianGrid, ComposedChart, Line, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import {
  changeMarks,
  DEFAULT_STEP_METRIC,
  STEP_METRIC_OPTIONS,
  stepFigureText,
  stepRows,
  stepScaleText,
  workflowBar,
  type StepMetric,
  type StepRow,
} from '../lib/templateSeries'
import { chartPalette } from '../lib/chartPalette'
import { useTheme } from '../lib/useTheme'
import { Choice } from './Choice'
import { changeLines, workflowDot, workflowTooltipHead, type ChartWorkflow } from './WorkflowChartParts'

const ROW_HEIGHT = 80

/** A Workflow on a row: where its point falls, next to what the point and the
 * tooltip need. */
type Datum = ChartWorkflow & {
  position: number | null
  /** The text of the Workflow's figure; `null` for a gap. */
  figure: string | null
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
        <h2 className="font-display text-lg font-semibold">Per step</h2>
        <div className="text-sm">
          <Choice label="Metric" options={STEP_METRIC_OPTIONS} value={metric} onChange={setMetric} />
        </div>
      </div>
      <ul className="mt-3 divide-y divide-border">
        {rows.map((row, index) => (
          <li key={row.id} className="flex items-center gap-4 py-2">
            <div className="w-40 shrink-0">
              <p className="truncate font-medium" title={row.id}>
                {row.id}
              </p>
              <p className="text-xs text-muted">{stepScaleText(metric, row)}</p>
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
      <p className="mt-2 text-xs text-muted">
        Each row is on its own scale, from its smallest to its largest value; a gap is a Workflow
        without the step or without a figure for it. Counters are over the Workflows shown.
      </p>
    </section>
  )
}

function Counters({ row }: { row: StepRow }) {
  const { failures, retries, takeovers, gateRefusals, conflictResolutions } = row.counters
  return (
    <div className="grid w-56 shrink-0 grid-cols-2 gap-x-3 text-xs text-muted">
      <span>{`Failures ${failures}`}</span>
      <span>{`Retries ${retries}`}</span>
      <span>{`Takeovers ${takeovers}`}</span>
      <span>{gateRefusals === null ? 'Gate refusals not recorded' : `Gate refusals ${gateRefusals}`}</span>
      <span className="col-span-2">{`Conflict resolutions ${conflictResolutions}`}</span>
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
  const { chrome, axisProps } = chartPalette(useTheme().theme)
  const data: Datum[] = shown.map((workflow, index) => ({
    ...workflowBar(workflow),
    label: `#${workflow.id}`,
    position: row.positions[index] ?? null,
    figure: row.values[index] == null ? null : stepFigureText(metric, row, index),
  }))

  return (
    <ResponsiveContainer
      width="100%"
      height="100%"
      initialDimension={{ width: 640, height: ROW_HEIGHT }}
    >
      <ComposedChart data={data} margin={{ top: 8, right: 8, bottom: 0, left: 8 }}>
        <CartesianGrid strokeDasharray="3 3" stroke={chrome.grid} vertical={false} />
        <XAxis dataKey="label" {...axisProps} hide={!showLabels} />
        <YAxis hide domain={[-0.1, 1.1]} />
        <Tooltip content={<StepTooltip />} />
        {changeLines(data, marks, chrome.changeLine)}
        <Line
          dataKey="position"
          stroke={chrome.rowLine}
          strokeWidth={1}
          connectNulls={false}
          dot={workflowDot(4, onOpen)}
          activeDot={false}
          isAnimationActive={false}
        />
      </ComposedChart>
    </ResponsiveContainer>
  )
}

function StepTooltip({ active, payload }: { active?: boolean; payload?: { payload: Datum }[] }) {
  const datum = payload?.[0]?.payload
  if (!active || datum === undefined || datum.figure === null) return null
  return (
    <div className="rounded border border-border bg-surface-2 p-2 text-xs shadow">
      {workflowTooltipHead(datum)}
      <p className="mt-1 font-medium">{datum.figure}</p>
    </div>
  )
}
