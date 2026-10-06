// What the "Run" form hands to the page that launches a Workflow (spec #97,
// step inputs spec #141).

import type { Step } from '../bindings/Step'

/** What the user chose: the launch body minus the template and the
 * project, which the page knows. */
export interface WorkflowRun {
  name?: string
  cwd: string
  /** Step id to the text typed for its `input`; absent when no step asks. */
  inputs?: Record<string, string>
}

/** The launch the form's fields make: the name trimmed and left out when
 * empty, the texts of the steps that ask for one kept exactly as typed (a
 * field never touched is an empty text, which the server refuses). */
export function workflowRun(
  cwd: string,
  name: string,
  steps: Step[],
  texts: Record<string, string>,
): WorkflowRun {
  const run: WorkflowRun = { cwd }
  if (name.trim() !== '') run.name = name.trim()
  const asking = steps.filter((step) => step.input !== null)
  if (asking.length > 0) {
    run.inputs = Object.fromEntries(asking.map((step) => [step.id, texts[step.id] ?? '']))
  }
  return run
}
