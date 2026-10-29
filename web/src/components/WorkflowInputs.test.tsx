import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { WorkflowInputs } from './WorkflowInputs'

describe('WorkflowInputs', () => {
  it('shows each question with the text given, in the template order', () => {
    const markup = renderToStaticMarkup(
      <WorkflowInputs
        inputs={[
          { id: 'idea', question: 'The feature to build', text: 'Add dark mode' },
          { id: 'branch', question: 'The branch to start from', text: 'main' },
        ]}
      />,
    )

    expect(markup).toContain('The feature to build')
    expect(markup).toContain('Add dark mode')
    expect(markup).toContain('The branch to start from')
    expect(markup.indexOf('Add dark mode')).toBeLessThan(markup.indexOf('The branch to start from'))
  })

  it('shows the text as plain text, keeping its line breaks and never as HTML or Markdown', () => {
    const markup = renderToStaticMarkup(
      <WorkflowInputs inputs={[{ id: 'x', question: 'Q', text: '# Title\n<img src=x onerror=alert(1)>' }]} />,
    )

    expect(markup).toMatch(/<pre[^>]*>[^<]*# Title\n&lt;img/)
    expect(markup).not.toContain('<img')
    expect(markup).not.toContain('<h1')
  })

  it('shows no section for a Workflow without inputs', () => {
    expect(renderToStaticMarkup(<WorkflowInputs inputs={[]} />)).toBe('')
  })
})
