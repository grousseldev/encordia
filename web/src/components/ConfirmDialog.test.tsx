import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { ConfirmDialog, type ConfirmDialogProps } from './ConfirmDialog'

function render(props: Partial<ConfirmDialogProps> = {}) {
  return renderToStaticMarkup(
    <ConfirmDialog
      title="Cancel workflow feature?"
      message="It can no longer be resumed."
      confirmLabel="Cancel workflow"
      dismissLabel="Keep workflow"
      pendingLabel="Cancelling…"
      tone="default"
      pending={false}
      error={null}
      onConfirm={() => {}}
      onDismiss={() => {}}
      {...props}
    />,
  )
}

/** The `<button …>` opening tag of the button whose text is `label`. */
function buttonTag(markup: string, label: string): string {
  const match = markup.match(new RegExp(`<button[^>]*>${label}</button>`))
  if (match === null) throw new Error(`no button "${label}" in ${markup}`)
  return match[0]
}

describe('ConfirmDialog', () => {
  it('is a modal dialog labelled by its title, with the message and both buttons', () => {
    const markup = render()

    expect(markup).toContain('role="dialog"')
    expect(markup).toContain('aria-modal="true"')
    const labelledBy = markup.match(/aria-labelledby="([^"]+)"/)?.[1]
    expect(labelledBy).toBeDefined()
    expect(markup).toMatch(
      new RegExp(`<h2[^>]*id="${labelledBy}"[^>]*>Cancel workflow feature\\?</h2>`),
    )
    expect(markup).toContain('It can no longer be resumed.')
    expect(markup).toContain('>Cancel workflow</button>')
    expect(markup).toContain('>Keep workflow</button>')
  })

  it('makes the confirm button look dangerous only for the danger tone', () => {
    const danger = buttonTag(render({ tone: 'danger' }), 'Cancel workflow')
    const plain = buttonTag(render({ tone: 'default' }), 'Cancel workflow')

    expect(danger).toContain('bg-red-600')
    expect(plain).not.toContain('bg-red-600')
  })

  it('does not disable the buttons nor show the pending label while idle', () => {
    const markup = render()

    expect(buttonTag(markup, 'Cancel workflow')).not.toContain('disabled=""')
    expect(buttonTag(markup, 'Keep workflow')).not.toContain('disabled=""')
    expect(markup).not.toContain('Cancelling…')
  })

  it('disables both buttons and shows the pending label while pending', () => {
    const markup = render({ pending: true })

    expect(buttonTag(markup, 'Cancelling…')).toContain('disabled=""')
    expect(buttonTag(markup, 'Keep workflow')).toContain('disabled=""')
    expect(markup).not.toContain('>Cancel workflow</button>')
  })

  it("shows the server's refusal inside the dialog as an alert", () => {
    const markup = render({ error: 'the workflow is done' })

    expect(markup).toMatch(/role="alert"[^>]*>the workflow is done</)
    expect(markup).toContain('role="dialog"')
  })

  it('shows no alert without an error', () => {
    expect(render()).not.toContain('role="alert"')
  })

  it('renders the optional content between the message and the error', () => {
    const markup = render({
      children: <label>Discard 3 uncommitted files</label>,
      error: 'git refused',
    })

    const message = markup.indexOf('It can no longer be resumed.')
    const content = markup.indexOf('Discard 3 uncommitted files')
    const error = markup.indexOf('git refused')
    expect(message).toBeGreaterThan(-1)
    expect(content).toBeGreaterThan(message)
    expect(error).toBeGreaterThan(content)
  })

  it('renders nothing extra without optional content', () => {
    expect(render()).not.toContain('Discard')
  })

  it('disables the confirm button, and only it, when confirmDisabled', () => {
    const markup = render({ confirmDisabled: true })

    expect(buttonTag(markup, 'Cancel workflow')).toContain('disabled=""')
    expect(buttonTag(markup, 'Keep workflow')).not.toContain('disabled=""')
  })

  it('keeps the confirm button enabled when confirmDisabled is false', () => {
    const markup = render({ confirmDisabled: false })

    expect(buttonTag(markup, 'Cancel workflow')).not.toContain('disabled=""')
  })
})
