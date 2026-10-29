// The Workflow inputs a Workflow was launched with (milestone 6i, spec #314):
// each question of the frozen template with the text the user gave, as plain
// text in a <pre> (never Markdown). Nothing for a Workflow without any.

import type { WorkflowInputText } from '../bindings/WorkflowInputText'

export function WorkflowInputs({ inputs }: { inputs: WorkflowInputText[] }) {
  if (inputs.length === 0) return null
  return (
    <section aria-label="Inputs" className="mx-4 mt-3 shrink-0 text-sm">
      <h2 className="font-semibold">Inputs</h2>
      <dl className="mt-1 flex flex-col gap-2">
        {inputs.map((input) => (
          <div key={input.id}>
            <dt className="whitespace-pre-wrap text-neutral-700">{input.question}</dt>
            <dd>
              <pre className="mt-0.5 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded border border-neutral-200 bg-neutral-50 p-2 font-mono text-xs">
                {input.text}
              </pre>
            </dd>
          </div>
        ))}
      </dl>
    </section>
  )
}
