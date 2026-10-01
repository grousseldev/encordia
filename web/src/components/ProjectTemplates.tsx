// The project page's "Templates" section (milestone 5, spec #87): one row
// per template of the project's repository, with its name (a link to its
// page), description and step count, or "invalid · N errors". An invalid
// template stays listed. A valid one has a "Run" shortcut: its page with the
// Run form already open (`?run`). The list belongs to the page around it
// (`ProjectPage`); `null` is a list not loaded yet.

import { Link } from 'react-router'
import type { TemplateRow } from '../bindings/TemplateRow'
import { plural, templatePath } from '../lib/format'

export interface ProjectTemplatesProps {
  projectId: number
  templates: TemplateRow[] | null
}

export function ProjectTemplates({ projectId, templates }: ProjectTemplatesProps) {
  return (
    <section className="mt-6">
      <h2 className="text-lg font-semibold">Templates</h2>
      <TemplateList projectId={projectId} templates={templates} />
    </section>
  )
}

function TemplateList({ projectId, templates }: ProjectTemplatesProps) {
  if (templates === null) {
    return <p className="mt-2 text-sm text-neutral-500">Loading templates…</p>
  }
  if (templates.length === 0) {
    return (
      <p className="mt-2 text-sm text-neutral-500">
        No template in this project. Templates go in{' '}
        <code className="font-mono">.vibetrace/workflows/&lt;name&gt;.yaml</code>.
      </p>
    )
  }
  return (
    <ul className="mt-2 flex flex-col text-sm">
      {templates.map((template) => (
        <li
          key={template.name}
          className="flex items-baseline gap-4 border-b border-neutral-100 py-2"
        >
          <Link to={templatePath(projectId, template.name)} className="font-medium underline">
            {template.name}
          </Link>
          <span className="min-w-0 flex-1 text-neutral-600">{template.description}</span>
          {template.step_count === null ? (
            <span className="shrink-0 text-red-700">{`invalid · ${plural(template.errors.length, 'error')}`}</span>
          ) : (
            <>
              <span className="shrink-0 text-neutral-500">{plural(template.step_count, 'step')}</span>
              <Link
                to={`${templatePath(projectId, template.name)}?run`}
                className="shrink-0 rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50"
              >
                Run
              </Link>
            </>
          )}
        </li>
      ))}
    </ul>
  )
}
