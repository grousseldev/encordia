// The project page's "Templates" section (milestone 5, spec #87): one row
// per template of the project's repository, with its name (a link to its
// page), description and step count, or "invalid · N errors". An invalid
// template stays listed. A valid one has a "Run" button, which opens the
// launch form in a modal (`onRun`, owned by `ProjectView`). A template with
// Workflows in progress (spec #236), valid or not, has an "In progress (N)"
// button before it, which lists them. The lists belong to the page around it
// (`ProjectPage`); `null` is a list not loaded yet.

import { Link } from 'react-router'
import type { TemplateOrigin } from '../bindings/TemplateOrigin'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { plural, templatePath } from '../lib/format'
import { inProgressWorkflows } from '../lib/inProgressWorkflows'
import { TemplateInProgress } from './TemplateInProgress'

export interface ProjectTemplatesProps {
  projectId: number
  templates: TemplateRow[] | null
  /** The project's Workflows, `null` while they load. */
  workflows: WorkflowRow[] | null
  /** Opens the launch form of a valid template. */
  onRun: (templateName: string) => void
}

export function ProjectTemplates({
  projectId,
  templates,
  workflows,
  onRun,
}: ProjectTemplatesProps) {
  return (
    <section className="mt-6">
      <h2 className="font-display text-lg font-semibold">Templates</h2>
      <TemplateList projectId={projectId} templates={templates} workflows={workflows} onRun={onRun} />
    </section>
  )
}

/** Where a template comes from; `null` for a local one. */
function originLabel(origin: TemplateOrigin): string | null {
  switch (origin.kind) {
    case 'local':
      return null
    case 'included':
      return `${origin.include} @ ${origin.commit.slice(0, 7)}`
    case 'not_fetched':
      return `${origin.include} · not fetched`
  }
}

function TemplateList({ projectId, templates, workflows, onRun }: ProjectTemplatesProps) {
  if (templates === null) {
    return <p className="mt-2 text-sm text-muted">Loading templates…</p>
  }
  if (templates.length === 0) {
    return (
      <p className="mt-2 text-sm text-muted">
        No template in this project. Templates go in{' '}
        <code className="font-mono">.encordia/workflows/&lt;name&gt;.yaml</code>.
      </p>
    )
  }
  return (
    <ul className="mt-2 grid grid-cols-[auto_minmax(0,1fr)_auto_auto_auto] gap-x-4 text-sm">
      {templates.map((template) => {
        const inProgress = inProgressWorkflows(workflows, template.name)
        return (
          <li
            key={template.name}
            className="col-span-full grid grid-cols-subgrid items-baseline border-b border-border py-2"
          >
            <Link
              to={templatePath(projectId, template.name)}
              className="whitespace-nowrap font-medium underline"
            >
              {template.name}
            </Link>
            <span className="text-muted">
              {originLabel(template.origin) !== null && (
                <span className="mr-2 rounded border border-border px-1 font-mono text-xs">
                  {originLabel(template.origin)}
                </span>
              )}
              {template.description}
            </span>
            {template.step_count === null ? (
              <span className="text-error">{`invalid · ${plural(template.errors.length, 'error')}`}</span>
            ) : (
              <span className="whitespace-nowrap text-muted">
                {plural(template.step_count, 'step')}
              </span>
            )}
            {/* Always there, so the Run button stays in its own column. */}
            {inProgress.length > 0 ? <TemplateInProgress workflows={inProgress} /> : <span />}
            {template.step_count !== null && (
              <button
                type="button"
                onClick={() => onRun(template.name)}
                className="btn-secondary px-3 py-1"
              >
                Run
              </button>
            )}
          </li>
        )
      })}
    </ul>
  )
}
