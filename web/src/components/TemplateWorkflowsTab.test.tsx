import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import { templateWorkflowRow } from '../test-data'
import { TemplateWorkflowsTab } from './TemplateWorkflowsTab'

function render(rows: TemplateWorkflowRow[] | null, error: string | null = null) {
  return renderToStaticMarkup(<TemplateWorkflowsTab rows={rows} error={error} onOpen={() => {}} />)
}

describe('TemplateWorkflowsTab', () => {
  it('says it is reading until the first answer, and why when it failed', () => {
    expect(render(null)).toContain('Reading workflows…')
    expect(render(null, 'Could not read.')).toContain('Could not read.')
  })

  it('says a template with no Workflow has no series', () => {
    expect(render([])).toContain('No workflow of this template yet')
  })

  it('offers the three ranges, the last 20 pressed, and the three stackings, by step first', () => {
    const markup = render([templateWorkflowRow()])

    expect(markup).toContain('Cost per workflow')
    expect(markup).toMatch(/aria-pressed="true"[^>]*>Last 20</)
    expect(markup).toMatch(/aria-pressed="false"[^>]*>Last 50</)
    expect(markup).toMatch(/aria-pressed="false"[^>]*>All</)
    expect(markup).toMatch(/aria-pressed="true"[^>]*>Step</)
    expect(markup).toContain('>Model<')
    expect(markup).toContain('>Token kind<')
  })

  it('counts the LLM calls missing from the figures', () => {
    const unknown = { kind: 'estimated' as const, usd: 1, unknown_calls: 2 }

    expect(render([templateWorkflowRow({ cost: unknown })])).toContain(
      '2 LLM calls of a model the price table does not know are missing',
    )
  })
})
