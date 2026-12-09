// What the charts of a template's Workflows tab share (milestone 7c, spec
// #214): a Workflow's point styled by its status, the dotted lines that flag
// a template change and the head of a Workflow's tooltip. "Cost per
// workflow", "Time per workflow" and each "Per step" row draw them alike.

import { ReferenceLine, type DotItemDotProps } from 'recharts'
import { formatTimestamp } from '../lib/format'
import { pointStyle, type WorkflowBar } from '../lib/templateSeries'

/** A Workflow placed on a chart: its bar next to the label of the x-axis. */
export type ChartWorkflow = WorkflowBar & { label: string }

/** The `dot` of a chart's Line: each Workflow's point, `radius` wide, styled
 * by its status ([`pointStyle`]), opening the Workflow on a click. */
export function workflowDot(radius: number, onOpen: (workflowId: number) => void) {
  return function WorkflowDot({ key, cx, cy, payload }: DotItemDotProps) {
    const workflow = payload as ChartWorkflow | undefined
    if (cx === undefined || cy === undefined || workflow === undefined) return <g key={key} />
    const style = pointStyle(workflow.status)
    if (style.outlined) {
      return (
        <g key={key} cursor="pointer" onClick={() => onOpen(workflow.id)}>
          <circle
            cx={cx}
            cy={cy}
            r={radius}
            style={{ fill: 'var(--color-surface)', stroke: style.color }}
            strokeWidth={2}
          />
          <circle cx={cx} cy={cy} r={radius / 2} style={{ fill: style.color, stroke: 'none' }} />
        </g>
      )
    }
    return (
      <circle
        key={key}
        cx={cx}
        cy={cy}
        r={radius}
        style={{
          fill: style.hollow ? 'var(--color-surface)' : style.color,
          stroke: style.color,
        }}
        strokeWidth={2}
        cursor="pointer"
        onClick={() => onOpen(workflow.id)}
      />
    )
  }
}

/** A dotted vertical line at each Workflow of `data` that `marks` holds: its
 * frozen template differs from the previous Workflow's. Children of the
 * chart, not a component: Recharts reads its own children. */
export function changeLines(data: ChartWorkflow[], marks: Set<number>, color: string) {
  return data
    .filter((workflow) => marks.has(workflow.id))
    .map((workflow) => (
      <ReferenceLine
        key={workflow.id}
        x={workflow.label}
        stroke={color}
        strokeDasharray="2 3"
        ifOverflow="extendDomain"
      />
    ))
}

/** The head of a Workflow's tooltip: its name, status and dates, and
 * whether its template changed. A function, not a component, like the other
 * parts: this file only shares pieces of the charts. */
export function workflowTooltipHead(workflow: WorkflowBar) {
  return (
    <>
      <p className="font-medium">{`${workflow.name} (#${workflow.id})`}</p>
      <p>{workflow.status}</p>
      <p className="text-muted">{`Started ${formatTimestamp(workflow.startedAt)}`}</p>
      {workflow.endedAt !== null && (
        <p className="text-muted">{`Ended ${formatTimestamp(workflow.endedAt)}`}</p>
      )}
      {workflow.templateChanged && <p>Template changed</p>}
    </>
  )
}
