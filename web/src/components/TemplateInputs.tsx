// The Workflow inputs a template declares (milestone 6i, spec #314): what
// the Run box will ask, listed above the steps so a reader knows before
// opening it. Nothing for a template without any.

import type { WorkflowInput } from '../bindings/WorkflowInput'

export function TemplateInputs({ inputs }: { inputs: WorkflowInput[] }) {
  if (inputs.length === 0) return null
  return (
    <section aria-label="Inputs" className="mx-4 mt-3 shrink-0 text-sm">
      <h2 className="font-semibold">Inputs</h2>
      <ul className="mt-1 flex flex-col gap-1">
        {inputs.map((input) => (
          <li key={input.id} className="flex gap-3">
            <code className="w-32 shrink-0 truncate font-mono text-xs" title={input.id}>
              {input.id}
            </code>
            <span className="whitespace-pre-wrap text-neutral-700">{input.question}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}
