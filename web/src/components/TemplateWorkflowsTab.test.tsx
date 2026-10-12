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

  it('offers the time per workflow with the Waiting time as a whole by default, breakable by cause', () => {
    const markup = render([templateWorkflowRow()])

    expect(markup).toContain('Time per workflow')
    expect(markup).toMatch(/aria-pressed="true"[^>]*>Total</)
    expect(markup).toMatch(/aria-pressed="false"[^>]*>By cause</)
  })

  it('says the waiting of Workflows from before 7b is not recorded, and only then', () => {
    const old = templateWorkflowRow({
      id: 2,
      waiting: {
        gate_ms: 0,
        user_ms: 0,
        queue_ms: 0,
        stopped_ms: 0,
        other_ms: 0,
        not_recorded_ms: 1_800_000,
      },
    })

    expect(render([templateWorkflowRow(), old])).toContain(
      'The waiting of 1 workflow launched before waiting causes were recorded is shown as not recorded.',
    )
    expect(render([templateWorkflowRow()])).not.toContain('shown as not recorded')
  })
})
