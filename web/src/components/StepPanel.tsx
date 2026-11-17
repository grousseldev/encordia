// The template page's side panel (milestone 5, spec #87): a step's fields,
// its prompt and its deliverable. The prompt and the deliverable are text
// the template's author wrote: they are rendered as preformatted plain text
// (React escapes it), never interpreted as HTML.

import type { Step } from '../bindings/Step'
import { sourceLabel } from '../lib/terminal'
import { ResizablePanel } from './ResizablePanel'

export function StepPanel({ step }: { step: Step }) {
  return (
    <ResizablePanel
      kind="template"
      defaultClassName="w-96 min-w-96"
      minWidth={384}
      className="overflow-y-auto border-l border-border bg-surface p-4 text-sm"
    >
      <h2 className="font-display text-base font-semibold">{step.id}</h2>
      <div className="mt-2">
        <Field label="Source" value={sourceLabel(step.source)} />
        <Field label="Model" value={step.model} />
        <Field label="Effort" value={step.effort} />
        <Field label="Skills" value={step.skills.length === 0 ? 'none' : step.skills.join(', ')} />
        <Field label="Needs" value={step.needs.length === 0 ? 'none' : step.needs.join(', ')} />
        <Field label="For each" value={step.for_each ?? 'no'} />
        <Field label="Interactive" value={step.interactive ? 'yes' : 'no'} />
        <Field label="Gate" value={step.gate ? 'yes' : 'no'} />
      </div>
      <h3 className="font-display mt-4 font-medium">Prompt</h3>
      <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-surface-2 p-2 font-mono text-xs">
        {step.prompt}
      </pre>
      <h3 className="font-display mt-4 font-medium">Deliverable</h3>
      {step.deliverable === null ? (
        <p className="mt-2 text-muted">None declared.</p>
      ) : (
        <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-surface-2 p-2 font-mono text-xs">
          {step.deliverable}
        </pre>
      )}
    </ResizablePanel>
  )
}

function Field({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-border py-1">
      <span className="shrink-0 text-muted">{label}</span>
      <span className="break-words text-right">{value}</span>
    </div>
  )
}
