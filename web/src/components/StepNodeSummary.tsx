// The text lines of a step node, on the template graph and on the Workflow
// graph: its Source (by display name, as everywhere else), effort, model and
// skills.

import type { StepGraphNode } from '../lib/graph'
import { sourceLabel } from '../lib/terminal'

export function StepNodeSummary({
  data,
}: {
  data: Pick<StepGraphNode, 'source' | 'effort' | 'model' | 'skills'>
}) {
  const skills = data.skills.join(', ')
  return (
    <>
      <div className="truncate text-neutral-500">
        {sourceLabel(data.source)} · {data.effort}
      </div>
      <div className="truncate text-neutral-500" title={data.model}>
        {data.model}
      </div>
      <div className="truncate text-neutral-500" title={skills}>
        {skills === '' ? 'no skill' : skills}
      </div>
    </>
  )
}
