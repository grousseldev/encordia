import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { AddProjectForm } from './AddProjectForm'

function render(error: string | null) {
  return renderToStaticMarkup(<AddProjectForm error={error} pending={false} onSubmit={() => {}} />)
}

describe('AddProjectForm', () => {
  it('has a path field and an Add project button', () => {
    const markup = render(null)

    expect(markup).toContain('<input')
    expect(markup).toContain('Add project')
  })

  it("shows the server's message under the field", () => {
    const markup = render('path must be absolute')

    expect(markup).toContain('path must be absolute')
    expect(markup.indexOf('<input')).toBeLessThan(markup.indexOf('path must be absolute'))
  })

  it('shows no message when there is no error', () => {
    expect(render(null)).not.toContain('role="alert"')
  })
})
