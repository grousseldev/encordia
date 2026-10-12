// The template page's Workflows tab (milestone 7c, spec #214): the template's
// Workflows in launch order, charted as "Cost per workflow" (bars stacked by
// step, model or token kind) and "Time per workflow" (the Active time and the
// Waiting time, the latter breakable down by cause), each on one common
// scale, over one shared range. Each Workflow's total is a point styled by its
// status (done plain, failed red, stopped orange, the one in progress
// hollow), a dotted line flags a Workflow whose frozen template differs from
// the previous one's, and a click on a bar or a point opens the Workflow. The
// read belongs to the page around it (`TemplatePage`); `null` is a first read
// not answered yet. The figures are `lib/templateSeries`'s.

import { useState, type ReactNode } from 'react'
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
import { PALETTE } from '../lib/chartPalette'
import {
  formatCost,
  formatCostPart,
  formatDurationMs,
  formatTimestamp,
  formatUsd,
  plural,
} from '../lib/format'
import {
  changeMarks,
  COST_STACKINGS,
  costChart,
  DEFAULT_RANGE,
  inRange,
  pointStyle,
  RANGES,
  TIME_BREAKDOWNS,
  timeChart,
  type CostSeries,
  type CostStacking,
  type Range,
  type TimeBreakdown,
  type WorkflowBar,
} from '../lib/templateSeries'
import { Choice } from './Choice'
import { TemplateStepRows } from './TemplateStepRows'

export interface TemplateWorkflowsTabProps {
  /** The template's Workflows in launch order; `null` until the first read. */
  rows: TemplateWorkflowRow[] | null
  /** Why the route could not be read, if it could not. */
  error: string | null
  /** Opens the Workflow `id`. */
  onOpen: (workflowId: number) => void
}

const CHART_HEIGHT = 300

export function TemplateWorkflowsTab({ rows, error, onOpen }: TemplateWorkflowsTabProps) {
  const [range, setRange] = useState<Range>(DEFAULT_RANGE)
  const [stacking, setStacking] = useState<CostStacking>('step')
  const [breakdown, setBreakdown] = useState<TimeBreakdown>('total')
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
  const marks = new Set(changeMarks(shown))
  const cost = costChart(shown, stacking)
  const time = timeChart(shown, breakdown)
  const unknownCalls = cost.bars.reduce((sum, bar) => sum + bar.cost.unknown_calls, 0)
  const notRecorded = shown.filter((row) => row.waiting.not_recorded_ms > 0).length

  return (
    <section className="mt-4">
      <div className="flex justify-end text-sm">
        <Choice label="Range" options={RANGES} value={range} onChange={setRange} />
      </div>
      <WorkflowChart
        title="Cost per workflow"
        controls={
          <Choice
            label="Stack by"
            options={COST_STACKINGS}
            value={stacking}
            onChange={setStacking}
          />
        }
        series={cost.series}
        bars={cost.bars}
        stackId="cost"
        tick={formatUsd}
        figure={(bar, usd) => formatCostPart(bar.cost, usd)}
        totalText={(bar) => `Total ${formatCost(bar.cost)}`}
        marks={marks}
        onOpen={onOpen}
      />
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
      <WorkflowChart
        title="Time per workflow"
        controls={
          <Choice
            label="Waiting time"
            options={TIME_BREAKDOWNS}
            value={breakdown}
            onChange={setBreakdown}
          />
        }
        series={time.series}
        bars={time.bars}
        stackId="time"
        tick={formatDurationMs}
        figure={(_, ms) => formatDurationMs(ms)}
        totalText={(bar) => `Elapsed ${formatDurationMs(bar.total)}`}
        marks={marks}
        onOpen={onOpen}
      />
      {notRecorded > 0 && (
        <p className="mt-2 text-sm text-neutral-500">
          {`The waiting of ${plural(notRecorded, 'workflow')} launched before waiting causes were recorded is shown as not recorded.`}
        </p>
      )}
      <TemplateStepRows shown={shown} onOpen={onOpen} />
    </section>
  )
}

/** What a chart draws of a Workflow: its bar's stacked values (under
 * `values`: a series key, a step id, may be any name, `id`, `status` or
 * `total` included, and must not shadow the bar's own fields) and its total,
 * where its point sits. */
type ChartBar = WorkflowBar & { values: Record<string, number | null>; total: number | null }

/** A Workflow of a chart: its bar next to the label of the x-axis. */
type Datum<B extends ChartBar> = B & { label: string }

/** One chart of the tab: a stacked bar per Workflow, the Workflow's total as
 * a point styled by its status, the template-change marks. */
function WorkflowChart<B extends ChartBar>({
  title,
  controls,
  series,
  bars,
  stackId,
  tick,
  figure,
  totalText,
  marks,
  onOpen,
}: {
  title: string
  controls: ReactNode
  series: CostSeries[]
  bars: B[]
  stackId: string
  /** The text of a tick of the axis. */
  tick: (value: number) => string
  /** The text of a series' figure of a Workflow, in the tooltip. */
  figure: (bar: B, value: number) => string
  /** The text of a Workflow's total, in the tooltip. */
  totalText: (bar: B) => string
  marks: Set<number>
  onOpen: (workflowId: number) => void
}) {
  const data: Datum<B>[] = bars.map((bar) => ({ ...bar, label: `#${bar.id}` }))
  return (
    <>
      <div className="mt-6 flex flex-wrap items-baseline justify-between gap-4 first:mt-0">
        <h2 className="text-lg font-semibold">{title}</h2>
        <div className="flex gap-4 text-sm">{controls}</div>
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
            <YAxis width={56} tickFormatter={tick} fontSize={11} />
            <Tooltip content={<WorkflowTooltip figure={figure} totalText={totalText} />} />
            <Legend />
            {series.map((entry, index) => (
              <Bar
                key={entry.key}
                dataKey={(datum: Datum<B>) => datum.values[entry.key]}
                name={entry.label}
                stackId={stackId}
                fill={PALETTE[index % PALETTE.length]}
                cursor="pointer"
                onClick={(item: { payload?: Datum<B> }) => {
                  if (item.payload !== undefined) onOpen(item.payload.id)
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
                const payload = props.payload as Datum<B> | undefined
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
    </>
  )
}

/** The tooltip of a Workflow: its name, status and dates, then the figures
 * of the stack and its total. */
function WorkflowTooltip<B extends ChartBar>({
  active,
  payload,
  figure,
  totalText,
}: {
  active?: boolean
  payload?: { payload: Datum<B>; name?: string; value?: number | string | null; color?: string }[]
  figure: (bar: B, value: number) => string
  totalText: (bar: B) => string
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
            {`${entry.name}: ${figure(datum, Number(entry.value))}`}
          </p>
        ))}
      <p className="mt-1 font-medium">{totalText(datum)}</p>
    </div>
  )
}
