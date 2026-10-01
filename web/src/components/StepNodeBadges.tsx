// The badges of a step node in the step graphs: how the step runs
// (interactive, gate, for_each) and, on a Workflow's graph, that the user
// took it over (spec #109).

import type { StepNodeData } from '../lib/layout'

function Badge({ children, title }: { children: string; title?: string }) {
  return (
    <span
      title={title}
      className="rounded bg-neutral-100 px-1.5 py-0.5 text-[11px] text-neutral-700"
    >
      {children}
    </span>
  )
}

export function StepNodeBadges({ data }: { data: StepNodeData }) {
  return (
    <div className="flex flex-wrap gap-1">
      {data.interactive && <Badge>interactive</Badge>}
      {data.gate && <Badge>gate</Badge>}
      {data.forEach !== null && (
        <Badge title={`Runs once for each item of ${data.forEach}`}>{`× ${data.forEach}`}</Badge>
      )}
      {data.takenOver === true && (
        <Badge title="You took this step over: its session was resumed in a Terminal">
          taken over
        </Badge>
      )}
    </div>
  )
}
