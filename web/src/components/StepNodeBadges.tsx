// The badges of a step node in the step graphs: how the step runs
// (interactive, gate, for_each, parallel) and, on a Workflow's graph, that the user
// took it over (spec #109) and how an item of a parallel step was merged
// (spec #138) and its Conflict resolution (spec #285).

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
      {data.parallel && <Badge title="The items of this step run at the same time">parallel</Badge>}
      {data.takenOver === true && (
        <Badge title="You took this step over: its session was resumed in a Terminal">
          taken over
        </Badge>
      )}
      {data.warning != null && <Badge title={data.warning}>warning</Badge>}
      {data.merge?.state === 'merged' && (
        <Badge title={`Merged into the workflow's directory as ${data.merge.commit}`}>merged</Badge>
      )}
      {data.merge?.state === 'nothing' && (
        <Badge title="Its branch had no commit: there was nothing to merge">nothing to merge</Badge>
      )}
      {data.conflict === 'running' && (
        <Badge title="Its merge conflicted: its session is resolving the conflict">
          resolving conflict
        </Badge>
      )}
      {data.conflict === 'resolved' && (
        <Badge title="Its merge conflicted and its session resolved the conflict">
          conflict resolved
        </Badge>
      )}
    </div>
  )
}
