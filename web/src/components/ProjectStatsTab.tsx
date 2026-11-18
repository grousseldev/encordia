// The project page's Stats tab (milestone 7c, spec #214): the cost of all
// the project's sessions over time, per day, week or month in the browser's
// local time, as stacked bars: in or outside a Workflow, or, by choice, by
// model or by token kind; then the Active and Waiting time of its Workflows
// per the same period, and the templates that have Workflows, each linking to
// its Workflows tab. The read belongs to the page around it (`ProjectPage`);
// `null` is a first read not answered yet. The grouping is
// `lib/costPeriods`'s.

import { useState } from 'react'
import { Link } from 'react-router'
import { Bar, BarChart, CartesianGrid, Legend, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'
import type { ProjectStats } from '../bindings/ProjectStats'
import { chartPalette } from '../lib/chartPalette'
import { useTheme } from '../lib/useTheme'
import {
  groupCostPoints,
  groupTimePoints,
  PERIODS,
  STACKINGS,
  type Period,
  type Stacking,
  type CostPeriod,
} from '../lib/costPeriods'
import {
  formatCostPart,
  formatDurationMs,
  formatUsd,
  plural,
  templatePath,
  unknownCallsText,
} from '../lib/format'
import { Choice } from './Choice'
import { CostText } from './CostText'

export interface ProjectStatsTabProps {
  /** The project's id: where the templates' links lead. */
  projectId: number
  /** The project's stats; `null` until the first read. */
  stats: ProjectStats | null
  /** Why the route could not be read, if it could not. */
  error: string | null
}

const CHART_HEIGHT = 280

export function ProjectStatsTab({ projectId, stats, error }: ProjectStatsTabProps) {
  const [period, setPeriod] = useState<Period>('day')
  const [stacking, setStacking] = useState<Stacking>('workflow')
  const { palette, pairColors, chrome, axisProps } = chartPalette(useTheme().theme)
  if (error !== null) return <p className="mt-4 text-sm text-error">{error}</p>
  if (stats === null) return <p className="mt-4 text-sm text-muted">Reading stats…</p>

  const chart = groupCostPoints(stats.cost_points, period, stacking)
  const timeData = groupTimePoints(stats.time_points, period)
  const colors = stacking === 'workflow' ? pairColors : palette
  const unknownCalls = chart.periods.reduce((sum, entry) => sum + entry.cost.unknown_calls, 0)
  return (
    <section className="mt-4">
      <div className="flex flex-wrap items-baseline justify-between gap-4">
        <h2 className="font-display text-lg font-semibold">Cost over time</h2>
        <div className="flex gap-4 text-sm">
          <Choice label="Period" options={PERIODS} value={period} onChange={setPeriod} />
          <Choice label="Stack by" options={STACKINGS} value={stacking} onChange={setStacking} />
        </div>
      </div>
      {chart.periods.length === 0 ? (
        <p className="mt-3 text-sm text-muted">No LLM call in this project yet.</p>
      ) : (
        <div className="mt-3" style={{ height: CHART_HEIGHT }}>
          <ResponsiveContainer
            width="100%"
            height="100%"
            initialDimension={{ width: 640, height: CHART_HEIGHT }}
          >
            <BarChart data={chart.periods} margin={{ top: 4, right: 8, bottom: 0, left: 0 }}>
              <CartesianGrid strokeDasharray="3 3" stroke={chrome.grid} />
              <XAxis dataKey="key" {...axisProps} />
              <YAxis width={56} tickFormatter={formatUsd} {...axisProps} />
              <Tooltip
                contentStyle={chrome.tooltip}
                formatter={(value, name, item: { payload?: CostPeriod }) => [
                  item.payload === undefined
                    ? formatUsd(Number(value))
                    : formatCostPart(item.payload.cost, Number(value)),
                  name,
                ]}
              />
              <Legend />
              {chart.series.map((series, index) => (
                <Bar
                  key={series.key}
                  dataKey={(entry: CostPeriod) => entry.values[series.key]}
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
        <p className="mt-2 text-sm text-muted">
          {`${unknownCallsText(unknownCalls, 'these figures')}.`}
        </p>
      )}
      <h2 className="font-display mt-8 text-lg font-semibold">Time of the workflows</h2>
      {timeData.length === 0 ? (
        <p className="mt-3 text-sm text-muted">No workflow in this project yet.</p>
      ) : (
        <div className="mt-3" style={{ height: CHART_HEIGHT }}>
          <ResponsiveContainer
            width="100%"
            height="100%"
            initialDimension={{ width: 640, height: CHART_HEIGHT }}
          >
            <BarChart data={timeData} margin={{ top: 4, right: 8, bottom: 0, left: 0 }}>
              <CartesianGrid strokeDasharray="3 3" stroke={chrome.grid} />
              <XAxis dataKey="key" {...axisProps} />
              <YAxis width={56} tickFormatter={formatDurationMs} {...axisProps} />
              <Tooltip contentStyle={chrome.tooltip} formatter={(value, name) => [formatDurationMs(Number(value)), name]} />
              <Legend />
              <Bar
                dataKey="activeMs"
                name="Active"
                stackId="time"
                fill={pairColors[0]}
                isAnimationActive={false}
              />
              <Bar
                dataKey="waitingMs"
                name="Waiting"
                stackId="time"
                fill={pairColors[1]}
                isAnimationActive={false}
              />
            </BarChart>
          </ResponsiveContainer>
        </div>
      )}
      <h2 className="font-display mt-8 text-lg font-semibold">Templates</h2>
      {stats.templates.length === 0 ? (
        <p className="mt-3 text-sm text-muted">No template has a workflow yet.</p>
      ) : (
        <ul className="mt-3 divide-y divide-border text-sm">
          {stats.templates.map((template) => (
            <li key={template.name} className="flex flex-wrap items-baseline gap-x-4 py-2">
              <Link
                to={`${templatePath(projectId, template.name)}?tab=workflows`}
                className="font-medium hover:underline"
              >
                {template.name}
              </Link>
              <span className="text-muted">{plural(template.workflow_count, 'workflow')}</span>
              <span className="text-muted">
                last <CostText cost={template.last_cost} />
              </span>
              {!template.in_repository && (
                <span className="text-muted">no longer in the repository</span>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
