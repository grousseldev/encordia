import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { RunWorkflowForm } from './RunWorkflowForm'

function render(error: string | null = null) {
  return renderToStaticMarkup(
    <RunWorkflowForm
      templateName="feature"
      root="/Users/demo/code/my-app"
      worktrees={[{ name: 'feat-x', path: '/Users/demo/code/my-app-feat-x' }]}
      now={new Date(2026, 0, 5, 9, 7)}
      error={error}
      pending={false}
      onSubmit={() => {}}
      onCancel={() => {}}
    />,
  )
}

describe('RunWorkflowForm', () => {
  it('shows the name the server will generate as the optional name field placeholder', () => {
    const markup = render()

    expect(markup).toContain('placeholder="feature 2026-01-05 09:07"')
    expect(markup).toContain('aria-label="Workflow name"')
  })

  it('offers the project root, then its worktrees, as working directories', () => {
    const markup = render()

    expect(markup).toContain('value="/Users/demo/code/my-app"')
    expect(markup).toContain('value="/Users/demo/code/my-app-feat-x"')
    expect(markup.indexOf('value="/Users/demo/code/my-app"')).toBeLessThan(
      markup.indexOf('value="/Users/demo/code/my-app-feat-x"'),
    )
    expect(markup).toContain('worktree feat-x')
  })

  it('has a Run button, and no message before a refusal', () => {
    const markup = render()

    expect(markup).toContain('>Run<')
    expect(markup).not.toContain('role="alert"')
  })

  it("shows the server's refusal under the form, line breaks kept and never as HTML", () => {
    const message = 'template "feature" is invalid\n  line 4: unknown key `<b>skils</b>`'

    const markup = render(message)

    expect(markup.indexOf('>Run<')).toBeLessThan(markup.indexOf('role="alert"'))
    expect(markup).toContain('template &quot;feature&quot; is invalid\n  line 4: unknown key `&lt;b&gt;skils&lt;/b&gt;`')
    expect(markup).not.toContain('<b>')
    expect(markup).toMatch(/<pre[^>]*role="alert"|role="alert"[^>]*>/)
  })
})
