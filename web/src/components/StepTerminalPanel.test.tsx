import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import { StepTerminalPanel, type StepTerminalPanelProps } from './StepTerminalPanel'

function render(props: Partial<StepTerminalPanelProps> = {}) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <StepTerminalPanel
        workflow={{ id: 7, name: 'Release run', step_id: 'implement', item_id: null }}
        preview={{ status: 'ready', deliverable: 'The plan.' }}
        pending={false}
        error={null}
        onDone={() => {}}
        {...props}
      />
    </MemoryRouter>,
  )
}

/** The opening tag of the button whose label is `label`. */
function buttonTag(markup: string, label: string): string {
  const match = new RegExp(`<button[^>]*>${label}</button>`).exec(markup)
  if (match === null) throw new Error(`no button ${label} in ${markup}`)
  return match[0]
}

describe('StepTerminalPanel', () => {
  it('names the Workflow and the step, linked back to the step on the Workflow page', () => {
    const markup = render()

    expect(markup).toContain('Workflow Release run · step implement')
    expect(markup).toContain('href="/workflows/7?step=implement"')
  })

  it('names the item and links to its panel when the Terminal runs an item', () => {
    const markup = render({
      workflow: { id: 7, name: 'Release run', step_id: 'implement', item_id: 't42' },
    })

    expect(markup).toContain('Workflow Release run · step implement · item t42')
    expect(markup).toContain('href="/workflows/7?step=implement&amp;item=t42"')
  })

  it('escapes a Workflow name that looks like markup', () => {
    const markup = render({ workflow: { id: 7, name: '<b>x</b>', step_id: 's', item_id: null } })

    expect(markup).not.toContain('<b>x</b>')
    expect(markup).toContain('&lt;b&gt;x&lt;/b&gt;')
  })

  it("shows the server's deliverable in full, as Markdown with its raw HTML as text, never folded away", () => {
    const markup = render({
      preview: { status: 'ready', deliverable: 'Do <b>this</b>\n\n- **then** that' },
    })

    expect(markup).not.toContain('<details')
    expect(markup).toContain('>Deliverable</h2>')
    expect(markup).not.toContain('last reply')
    expect(markup).toContain('Do &lt;b&gt;this&lt;/b&gt;')
    expect(markup).not.toContain('<b>this</b>')
    expect(markup).toContain('<li><strong>then</strong> that</li>')
  })

  it('says so, with a hint to ask the agent, when the session has no deliverable yet', () => {
    const markup = render({ preview: { status: 'ready', deliverable: null } })

    expect(markup).toContain('No deliverable yet')
    expect(markup).toContain('Ask the agent for its deliverable')
  })

  it('says so while the deliverable loads and when it cannot be read', () => {
    expect(render({ preview: { status: 'loading', deliverable: null } })).toContain('Loading')
    expect(render({ preview: { status: 'error', deliverable: null } })).toContain('Could not read')
  })

  it('keeps Step done enabled whatever the preview shows: the server is the judge', () => {
    for (const preview of [
      { status: 'ready', deliverable: null },
      { status: 'loading', deliverable: null },
      { status: 'error', deliverable: null },
    ] as const) {
      expect(buttonTag(render({ preview }), 'Step done')).not.toContain('disabled=""')
    }
  })

  it('offers Step done, disabled while the request is on its way', () => {
    expect(buttonTag(render(), 'Step done')).not.toContain('disabled=""')
    expect(buttonTag(render({ pending: true }), 'Step done')).toContain('disabled=""')
  })

  it("shows the server's message for a refusal as plain text", () => {
    const markup = render({ error: 'the session has <i>no reply</i>' })

    expect(markup).toContain('role="alert"')
    expect(markup).toContain('the session has &lt;i&gt;no reply&lt;/i&gt;')
  })

  it('shows no message without a refusal', () => {
    expect(render()).not.toContain('role="alert"')
  })
})
