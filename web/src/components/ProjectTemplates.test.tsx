import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { templateRow, workflowRow } from '../test-data'
import { ProjectTemplates } from './ProjectTemplates'
import { InProgressPanel } from './TemplateInProgress'

function render(templates: TemplateRow[] | null, workflows: WorkflowRow[] | null = []) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectTemplates projectId={7} templates={templates} workflows={workflows} onRun={() => {}} />
    </MemoryRouter>,
  )
}

describe('ProjectTemplates', () => {
  it('lists a valid template: name linking to its page, description and step count', () => {
    const markup = render([
      templateRow({
        name: 'feature',
        description: 'Develop one feature',
        step_count: 9,
      }),
    ])

    expect(markup).toContain('href="/projects/7/templates/feature"')
    expect(markup).toContain('>feature<')
    expect(markup).toContain('Develop one feature')
    expect(markup).toContain('9 steps')
    expect(markup).not.toContain('invalid')
  })

  it('shows the origin of an Included template and of one not fetched, none for a local one', () => {
    const markup = render([
      templateRow({ name: 'mine' }),
      templateRow({
        name: 'shared-one',
        origin: { kind: 'included', include: 'team', commit: 'abcdef0123456789' },
      }),
      templateRow({
        name: 'later',
        step_count: null,
        origin: { kind: 'not_fetched', include: 'team' },
        errors: [{ line: null, message: 'the Include "team" is not fetched' }],
      }),
    ])

    expect(markup).toContain('team @ abcdef0')
    expect(markup).toContain('team · not fetched')
    expect(markup.match(/font-mono text-xs/g)).toHaveLength(2)
  })

  it('says "1 step" for a one-step template', () => {
    const markup = render([templateRow({ step_count: 1 })])

    expect(markup).toContain('1 step<')
    expect(markup).not.toContain('1 steps')
  })

  it('keeps an invalid template listed, marked invalid with its error count', () => {
    const markup = render([
      templateRow({
        name: 'broken',
        description: null,
        step_count: null,
        errors: [
          { line: 3, message: 'unknown key `skils`' },
          { line: null, message: 'a cycle' },
        ],
      }),
    ])

    expect(markup).toContain('href="/projects/7/templates/broken"')
    expect(markup).toContain('invalid · 2 errors')
    expect(markup).not.toContain('steps')
  })

  it('says "1 error" for a template with a single error', () => {
    const markup = render([
      templateRow({
        step_count: null,
        errors: [{ line: 1, message: 'bad version' }],
      }),
    ])

    expect(markup).toContain('invalid · 1 error<')
  })

  it('offers Run on a valid template only', () => {
    const markup = render([
      templateRow({ name: 'ok', step_count: 2 }),
      templateRow({ name: 'broken', step_count: null, errors: [{ line: 1, message: 'bad' }] }),
    ])

    expect(markup.match(/<button[^>]*>Run<\/button>/g)).toHaveLength(1)
    expect(markup.indexOf('>Run<')).toBeLessThan(markup.indexOf('>broken<'))
  })

  it('encodes a template name in its link', () => {
    const markup = render([templateRow({ name: 'a b' })])

    expect(markup).toContain('href="/projects/7/templates/a%20b"')
  })

  it('says where templates go when the project has none', () => {
    const markup = render([])

    expect(markup).toContain('.encordia/workflows/&lt;name&gt;.yaml')
    expect(markup).not.toContain('<ul')
  })

  it('says it is loading while the list is not known yet', () => {
    const markup = render(null)

    expect(markup).toContain('Loading templates')
    expect(markup).not.toContain('.encordia/workflows')
  })
})

describe('ProjectTemplates, In progress button (spec #236)', () => {
  const invalid = (name: string) =>
    templateRow({ name, step_count: null, errors: [{ line: 1, message: 'bad' }] })

  it('counts the running, waiting and stopped Workflows of the template, and no other', () => {
    const markup = render(
      [templateRow({ name: 'feature' }), templateRow({ name: 'bugfix' })],
      [
        workflowRow({ id: 1, template_name: 'feature', status: 'running' }),
        workflowRow({ id: 2, template_name: 'feature', status: 'waiting' }),
        workflowRow({ id: 3, template_name: 'feature', status: 'stopped' }),
        workflowRow({ id: 4, template_name: 'feature', status: 'failed' }),
        workflowRow({ id: 5, template_name: 'feature', status: 'done' }),
        workflowRow({ id: 6, template_name: 'feature-impl', status: 'running' }),
        workflowRow({ id: 7, template_name: 'bugfix', status: 'running' }),
      ],
    )

    expect(markup).toContain('In progress (3)<')
    expect(markup).toContain('In progress (1)<')
    expect(markup.match(/In progress \(/g)).toHaveLength(2)
  })

  it('sits before Run on its row', () => {
    const markup = render(
      [templateRow({ name: 'feature' })],
      [workflowRow({ template_name: 'feature', status: 'running' })],
    )

    expect(markup.indexOf('In progress (1)')).toBeLessThan(markup.indexOf('>Run<'))
  })

  it('has no button at 0, and Run keeps its own cell after an empty one', () => {
    const markup = render(
      [templateRow({ name: 'feature' })],
      [
        workflowRow({ template_name: 'feature', status: 'done' }),
        workflowRow({ template_name: 'feature', status: 'failed' }),
      ],
    )

    expect(markup).not.toContain('In progress')
    expect(markup).toMatch(/<span><\/span><button[^>]*>Run<\/button>/)
  })

  it('has no button while the Workflows are not loaded', () => {
    expect(render([templateRow()], null)).not.toContain('In progress')
  })

  it('shows the button on an invalid template that has Workflows in progress, with no Run', () => {
    const markup = render(
      [invalid('broken')],
      [workflowRow({ template_name: 'broken', status: 'waiting' })],
    )

    expect(markup).toContain('invalid · 1 error')
    expect(markup).toContain('In progress (1)<')
    expect(markup).not.toContain('>Run<')
  })

  it('keeps the button closed until it is clicked', () => {
    const markup = render(
      [templateRow({ name: 'feature' })],
      [workflowRow({ id: 9, template_name: 'feature', status: 'running' })],
    )

    expect(markup).toContain('aria-expanded="false"')
    expect(markup).not.toContain('href="/workflows/9"')
  })
})

describe('InProgressPanel', () => {
  const panel = (workflows: WorkflowRow[]) =>
    renderToStaticMarkup(
      <MemoryRouter>
        <InProgressPanel workflows={workflows} />
      </MemoryRouter>,
    )

  it('gives each Workflow a link to its page, in the order given, with no date', () => {
    const markup = panel([
      workflowRow({ id: 12, name: 'Second', status: 'running', started_at: '2026-03-04T05:06:07Z' }),
      workflowRow({ id: 3, name: 'First', status: 'stopped' }),
    ])

    expect(markup).toContain('href="/workflows/12"')
    expect(markup).toContain('>Second<')
    expect(markup).toContain('href="/workflows/3"')
    expect(markup.indexOf('>Second<')).toBeLessThan(markup.indexOf('>First<'))
    expect(markup).not.toContain('2026')
  })

  it('draws each status as a dot of its colour with the status as title and aria-label', () => {
    const markup = panel([
      workflowRow({ id: 1, status: 'running' }),
      workflowRow({ id: 2, status: 'waiting' }),
      workflowRow({ id: 3, status: 'stopped' }),
    ])

    for (const [status, color] of [
      ['running', 'bg-info'],
      ['waiting', 'bg-warning'],
      ['stopped', 'bg-pale'],
    ]) {
      const dot = markup.match(new RegExp(`<span[^>]*title="${status}"[^>]*>`))
      expect(dot, status).not.toBeNull()
      expect(dot![0]).toContain(`aria-label="${status}"`)
      expect(dot![0]).toContain(color)
    }
  })
})
