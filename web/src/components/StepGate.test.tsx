import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { StepGate, type StepGateProps } from './StepGate'

function render(props: Partial<StepGateProps> = {}) {
  return renderToStaticMarkup(
    <StepGate
      pending={false}
      error={null}
      onApprove={() => {}}
      onRefuse={() => {}}
      {...props}
    />,
  )
}

/** The opening tag of the button whose label is `label`. */
function buttonTag(markup: string, label: string): string {
  const match = new RegExp(`<button[^>]*>${label}</button>`).exec(markup)
  if (match === null) throw new Error(`no button ${label} in ${markup}`)
  return match[0]
}

describe('StepGate', () => {
  it('offers Approve and a comment to refuse with', () => {
    const markup = render()

    expect(buttonTag(markup, 'Approve')).not.toContain('disabled=""')
    expect(markup).toContain('<textarea')
    expect(markup).toContain('Refuse with a comment')
  })

  it('cannot refuse before a comment is written: the comment starts empty', () => {
    const markup = render()

    expect(buttonTag(markup, 'Refuse with a comment')).toContain('disabled=""')
  })

  it('disables both decisions while one is on its way', () => {
    const markup = render({ pending: true })

    expect(buttonTag(markup, 'Approve')).toContain('disabled=""')
    expect(buttonTag(markup, 'Refuse with a comment')).toContain('disabled=""')
  })

  it("shows the server's message for a decision it refused as plain text", () => {
    const markup = render({ error: 'the step is not waiting <b>any more</b>' })

    expect(markup).toContain('role="alert"')
    expect(markup).toContain('the step is not waiting &lt;b&gt;any more&lt;/b&gt;')
    expect(markup).not.toContain('<b>')
  })

  it('shows no message when there is nothing to report', () => {
    expect(render()).not.toContain('role="alert"')
  })
})
