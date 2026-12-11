import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { Step } from '../bindings/Step'
import { StepPanel } from './StepPanel'

const step: Step = {
  id: 'implement',
  source: 'omp',
  model: 'some-model',
  effort: 'max',
  interactive: false,
  gate: true,
  skills: ['implement', 'tdd'],
  needs: ['tickets', 'branch'],
  for_each: 'tickets',
  parallel: false,
  input: null,
  prompt: 'Line one\n<script>alert("prompt")</script>',
  deliverable: '<b>bold</b> list',
  deliverable_format: null,
  permissions: 'default',
  deliverables_from: ['tickets', 'branch'],
}

describe('StepPanel', () => {
  it('shows the step fields', () => {
    const markup = renderToStaticMarkup(<StepPanel step={step} />)

    expect(markup).toContain('implement')
    expect(markup).toContain('some-model')
    expect(markup).toContain('max')
    expect(markup).toContain('implement, tdd')
    expect(markup).toContain('tickets, branch')
  })

  it("shows the Source by its display name, OpenCode's included", () => {
    const shown = (source: Step['source']) =>
      renderToStaticMarkup(<StepPanel step={{ ...step, source }} />)

    expect(shown('claude-code')).toContain('Claude Code')
    expect(shown('omp')).toContain('oh-my-pi')
    expect(shown('opencode')).toContain('OpenCode')
  })

  it('renders the prompt and the deliverable as preformatted plain text, never as HTML', () => {
    const markup = renderToStaticMarkup(<StepPanel step={step} />)

    expect(markup).not.toContain('<script')
    expect(markup).not.toContain('<b>')
    expect(markup).toContain('&lt;script&gt;alert(&quot;prompt&quot;)&lt;/script&gt;')
    expect(markup).toContain('&lt;b&gt;bold&lt;/b&gt; list')
    expect(markup).toContain('<pre')
    expect(markup).toContain('Line one\n')
  })

  it('says so when the step declares no deliverable', () => {
    const markup = renderToStaticMarkup(<StepPanel step={{ ...step, deliverable: null }} />)

    expect(markup).toContain('None declared.')
  })
})
