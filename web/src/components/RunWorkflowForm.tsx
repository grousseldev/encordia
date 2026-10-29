// The template page's "Run" form (milestone 6, spec #97; step inputs, spec
// #141; Workflow inputs, spec #314): an optional Workflow name (its
// placeholder shows the name the server generates when it is left empty), the
// working directory, the project root or one of its worktrees, never a free
// path, as the "New session" form offers, one multi-line field per Workflow
// input the template declares, in its order, labelled with its question, then
// one per step that declares an `input`, in the template's step order,
// labelled with the step's question. The request itself belongs to the page
// around it (`TemplatePage`); the server's refusal, a plain-text message that
// can span several lines (an invalid template lists its errors, bad inputs
// their problems), is shown under the form. No rule is checked here: the
// texts go as typed.

import { useState, type FormEvent } from 'react'
import type { Step } from '../bindings/Step'
import type { WorkflowInput } from '../bindings/WorkflowInput'
import type { Worktree } from '../bindings/Worktree'
import { defaultWorkflowName } from '../lib/format'
import { workflowRun, type WorkflowRun } from '../lib/workflowRun'
import { CwdSelect } from './CwdSelect'

export interface RunWorkflowFormProps {
  templateName: string
  /** The project's root: the default working directory. */
  root: string
  worktrees: Worktree[]
  /** The Workflow inputs the template declares, in order: each gets a field. */
  inputs: WorkflowInput[]
  /** The template's steps, in order: each one with an `input` gets a field. */
  steps: Step[]
  /** The time the placeholder's generated name is computed from. */
  now?: Date
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onSubmit: (run: WorkflowRun) => void
  onCancel: () => void
}

const FIELD = 'rounded border border-neutral-300 px-2 py-1 text-sm'

export function RunWorkflowForm({
  templateName,
  root,
  worktrees,
  inputs,
  steps,
  now,
  error,
  pending,
  onSubmit,
  onCancel,
}: RunWorkflowFormProps) {
  const [cwd, setCwd] = useState(root)
  const [name, setName] = useState('')
  const [inputTexts, setInputTexts] = useState<Record<string, string>>({})
  const [texts, setTexts] = useState<Record<string, string>>({})

  function submit(event: FormEvent) {
    event.preventDefault()
    onSubmit(workflowRun(cwd, name, { inputs, texts: inputTexts }, { steps, texts }))
  }

  return (
    <form onSubmit={submit} className="border-b border-neutral-200 px-4 py-3">
      <div className="flex flex-wrap items-end gap-4">
        <label className="flex flex-col gap-1 text-sm">
          Name
          <input
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={defaultWorkflowName(templateName, now ?? new Date())}
            aria-label="Workflow name"
            className={`${FIELD} w-72`}
          />
        </label>
        <label className="flex flex-col gap-1 text-sm">
          Working directory
          <CwdSelect
            root={root}
            worktrees={worktrees}
            value={cwd}
            onChange={setCwd}
            className={FIELD}
          />
        </label>
      </div>
      {inputs.map((input) => (
        <InputField
          key={input.id}
          question={input.question}
          value={inputTexts[input.id] ?? ''}
          onChange={(value) => setInputTexts({ ...inputTexts, [input.id]: value })}
        />
      ))}
      {steps.map(
        (step) =>
          step.input !== null && (
            <InputField
              key={step.id}
              question={step.input}
              value={texts[step.id] ?? ''}
              onChange={(value) => setTexts({ ...texts, [step.id]: value })}
            />
          ),
      )}
      <div className="mt-3 flex gap-2">
        <button
          type="submit"
          disabled={pending}
          className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
        >
          Run
        </button>
        <button
          type="button"
          onClick={onCancel}
          className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
        >
          Cancel
        </button>
      </div>
      {error !== null && (
        <pre role="alert" className="mt-2 whitespace-pre-wrap text-sm text-red-600">
          {error}
        </pre>
      )}
    </form>
  )
}

/** One multi-line text field labelled with its question: a Workflow input's
 * or a step's `input`. */
function InputField({
  question,
  value,
  onChange,
}: {
  question: string
  value: string
  onChange: (value: string) => void
}) {
  return (
    <label className="mt-3 flex flex-col gap-1 text-sm">
      {question}
      <textarea
        value={value}
        onChange={(event) => onChange(event.target.value)}
        rows={3}
        className={`${FIELD} w-full`}
      />
    </label>
  )
}
