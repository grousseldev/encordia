import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { TemplateWarnings } from './TemplateWarnings'

describe('TemplateWarnings', () => {
  it('lists each warning with its line and points to inputs and {{id}}', () => {
    const markup = renderToStaticMarkup(
      <TemplateWarnings
        warnings={[
          { line: 10, message: 'step "grill": "input" is deprecated' },
          { line: 31, message: 'step "spec": "input" is deprecated' },
        ]}
      />,
    )

    expect(markup).toContain('role="note"')
    expect(markup).toContain('line 10')
    expect(markup).toContain('step &quot;grill&quot;: &quot;input&quot; is deprecated')
    expect(markup).toContain('line 31')
    expect(markup).toContain('inputs')
    expect(markup).toContain('{{id}}')
  })

  it('shows nothing without warnings', () => {
    expect(renderToStaticMarkup(<TemplateWarnings warnings={[]} />)).toBe('')
  })

  it('escapes a message instead of interpreting it as HTML', () => {
    const markup = renderToStaticMarkup(
      <TemplateWarnings warnings={[{ line: 1, message: '<img src=x onerror=alert(1)>' }]} />,
    )

    expect(markup).not.toContain('<img')
  })
})
