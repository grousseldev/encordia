// What the "Run" form hands to the page that launches a Workflow (spec #97,
// step inputs spec #141), and what the project page's "Run" modal knows of
// the template it runs.

import type { Step } from '../bindings/Step'
import type { TemplateError } from '../bindings/TemplateError'
import type { WorkflowInput } from '../bindings/WorkflowInput'
import type { TemplateDetailResult } from './api'

/** What the user chose: the launch body minus the template and the
 * project, which the page knows. */
export interface WorkflowRun {
  name?: string
  /** The project's root or one of its worktrees; absent for a new Workflow
   * worktree. */
  cwd?: string
  /** A new Workflow worktree (milestone 6j, ADR 0032) started from this
   * Start point's `ref`; absent when `cwd` is given. */
  newWorktree?: { from: string }
  /** Workflow input id to the text typed for it; absent when the template
   * declares no input. */
  workflowInputs?: Record<string, string>
  /** Step id to the text typed for its `input`; absent when no step asks. */
  inputs?: Record<string, string>
}

/** The Workflow inputs the template declares and the texts typed for them,
 * by input id. */
export interface WorkflowInputTexts {
  inputs: WorkflowInput[]
  texts: Record<string, string>
}

/** The template's steps and the texts typed for those that ask an `input`,
 * by step id. */
export interface StepInputTexts {
  steps: Step[]
  texts: Record<string, string>
}

/** Where the Workflow runs: a directory of the project, or a new Workflow
 * worktree started from a Start point. */
export type WorkflowPlace = { cwd: string } | { newWorktree: { from: string } }

/** The launch the form's fields make: the name trimmed and left out when
 * empty, the texts of the Workflow inputs (only when the template declares
 * some) and of the steps that ask for one kept exactly as typed (a field
 * never touched is an empty text, which the server refuses). */
export function workflowRun(
  place: WorkflowPlace,
  name: string,
  workflowInputs: WorkflowInputTexts,
  stepInputs: StepInputTexts,
): WorkflowRun {
  const run: WorkflowRun = { ...place }
  if (name.trim() !== '') run.name = name.trim()
  if (workflowInputs.inputs.length > 0) {
    run.workflowInputs = Object.fromEntries(
      workflowInputs.inputs.map((input) => [input.id, workflowInputs.texts[input.id] ?? '']),
    )
  }
  const asking = stepInputs.steps.filter((step) => step.input !== null)
  if (asking.length > 0) {
    run.inputs = Object.fromEntries(
      asking.map((step) => [step.id, stepInputs.texts[step.id] ?? '']),
    )
  }
  return run
}

/** The template the "Run" modal launches, as its detail read: its Workflow
 * inputs and steps (the form asks each one's question), or why the form cannot open. */
export type RunTemplate =
  | { state: 'loading' }
  | { state: 'ready'; inputs: WorkflowInput[]; steps: Step[] }
  | { state: 'invalid'; errors: TemplateError[] }
  | { state: 'unavailable'; message: string }

/** The modal's template from its detail query: its last answer wins over a
 * failed refetch; a template gone since the list was read, or invalid
 * since, never leaves the modal loading. */
export function runTemplate(data: TemplateDetailResult | undefined, failed: boolean): RunTemplate {
  if (data === undefined) {
    return failed
      ? { state: 'unavailable', message: 'Could not read the template. Close and try again.' }
      : { state: 'loading' }
  }
  if (!data.found || !data.detail.in_repository) {
    return { state: 'unavailable', message: 'This template is no longer in the project.' }
  }
  if (data.detail.steps === null) return { state: 'invalid', errors: data.detail.errors }
  return { state: 'ready', inputs: data.detail.inputs, steps: data.detail.steps }
}
