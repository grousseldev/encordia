import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TemplateRow } from '../bindings/TemplateRow'
import { templateRow } from '../test-data'
import { ProjectTemplates } from './ProjectTemplates'

function render(templates: TemplateRow[] | null) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectTemplates projectId={7} templates={templates} />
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

  it('offers Run on a valid template only, opening its page with the Run form open', () => {
    const markup = render([
      templateRow({ name: 'a b', step_count: 2 }),
      templateRow({ name: 'broken', step_count: null, errors: [{ line: 1, message: 'bad' }] }),
    ])

    expect(markup).toContain('href="/projects/7/templates/a%20b?run"')
    expect(markup).not.toContain('/templates/broken?run')
    expect(markup.match(/>Run</g)).toHaveLength(1)
  })

  it('encodes a template name in its link', () => {
    const markup = render([templateRow({ name: 'a b' })])

    expect(markup).toContain('href="/projects/7/templates/a%20b"')
  })

  it('says where templates go when the project has none', () => {
    const markup = render([])

    expect(markup).toContain('.vibetrace/workflows/&lt;name&gt;.yaml')
    expect(markup).not.toContain('<ul')
  })

  it('says it is loading while the list is not known yet', () => {
    const markup = render(null)

    expect(markup).toContain('Loading templates')
    expect(markup).not.toContain('.vibetrace/workflows')
  })
})
