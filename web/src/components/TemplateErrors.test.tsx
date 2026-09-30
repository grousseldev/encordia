import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { TemplateErrors } from './TemplateErrors'

describe('TemplateErrors', () => {
  it('lists each error with its line when it has one, and counts them', () => {
    const markup = renderToStaticMarkup(
      <TemplateErrors
        errors={[
          { line: 7, message: 'unknown key `skils`' },
          { line: null, message: 'missing field `version`' },
        ]}
      />,
    )

    expect(markup).toContain('Invalid template · 2 errors')
    expect(markup).toContain('line 7')
    expect(markup).toContain('unknown key `skils`')
    expect(markup).toContain('missing field `version`')
    expect(markup.match(/line \d+/g)).toEqual(['line 7'])
  })

  it('escapes a message instead of interpreting it as HTML', () => {
    const markup = renderToStaticMarkup(
      <TemplateErrors errors={[{ line: 1, message: '<img src=x onerror=alert(1)>' }]} />,
    )

    expect(markup).not.toContain('<img')
    expect(markup).toContain('&lt;img src=x onerror=alert(1)&gt;')
  })
})
