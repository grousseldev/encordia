import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { TemplateInputs } from './TemplateInputs'

describe('TemplateInputs', () => {
  it('lists each input with its id and question, in the template order', () => {
    const markup = renderToStaticMarkup(
      <TemplateInputs
        inputs={[
          { id: 'idea', question: 'The feature to build' },
          { id: 'branch', question: 'The branch to start from' },
        ]}
      />,
    )

    expect(markup).toContain('idea')
    expect(markup).toContain('The feature to build')
    expect(markup).toContain('branch')
    expect(markup).toContain('The branch to start from')
    expect(markup.indexOf('idea')).toBeLessThan(markup.indexOf('branch'))
  })

  it('shows nothing for a template without inputs', () => {
    expect(renderToStaticMarkup(<TemplateInputs inputs={[]} />)).toBe('')
  })

  it('escapes a question instead of interpreting it as HTML', () => {
    const markup = renderToStaticMarkup(
      <TemplateInputs inputs={[{ id: 'x', question: '<img src=x onerror=alert(1)>' }]} />,
    )

    expect(markup).not.toContain('<img')
  })
})
