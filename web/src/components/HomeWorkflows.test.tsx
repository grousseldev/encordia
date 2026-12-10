import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { InProgressWorkflowRow } from '../bindings/InProgressWorkflowRow'
import { inProgressWorkflowRow } from '../test-data'
import { HomeWorkflows } from './HomeWorkflows'

function render(workflows: InProgressWorkflowRow[]) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <HomeWorkflows workflows={workflows} />
    </MemoryRouter>,
  )
}

describe('HomeWorkflows', () => {
  it('titles the block with the number of Workflows in progress', () => {
    const markup = render([
      inProgressWorkflowRow({ id: 1 }),
      inProgressWorkflowRow({ id: 2, status: 'waiting' }),
    ])

    expect(markup).toMatch(/<h2[^>]*>Workflows in progress \(2\)<\/h2>/)
  })

  it('says there is none when the list is empty', () => {
    const markup = render([])

    expect(markup).toMatch(/<h2[^>]*>Workflows in progress \(0\)<\/h2>/)
    expect(markup).toContain('No workflow in progress')
  })

  it('shows a row with its status, name, project, template, activity, Elapsed time and Step cost', () => {
    const markup = render([
      inProgressWorkflowRow({
        id: 7,
        name: 'ship it',
        template_name: 'feature',
        status: 'waiting',
        project: { id: 12, name: 'my-app' },
        waiting: [{ step_id: 'spec', item_id: null, waiting_for: 'gate' }],
        elapsed_ms: 3_725_000,
        cost: { kind: 'recorded', usd: 1.25, unknown_calls: 0 },
      }),
    ])

    expect(markup).toContain('>waiting<')
    expect(markup).toContain('ship it')
    expect(markup).toContain('my-app')
    expect(markup).toContain('feature')
    expect(markup).toContain('Waiting for the Gate of step spec')
    expect(markup).toContain('1h02m')
    expect(markup).toContain('$1.2500')
  })

  it('links the name to the Workflow and groups rows under one project subtitle with its count', () => {
    const app = { id: 12, name: 'my-app' }
    const lib = { id: 13, name: 'my-lib' }
    const markup = render([
      inProgressWorkflowRow({ id: 7, name: 'ship it', project: app }),
      inProgressWorkflowRow({ id: 8, name: 'other', project: lib }),
      inProgressWorkflowRow({ id: 9, name: 'third', project: app }),
    ])

    expect(markup).toMatch(/<a [^>]*href="\/workflows\/7"[^>]*>ship it<\/a>/)
    expect(markup.match(/href="\/projects\/12"/g)).toHaveLength(1)
    expect(markup.match(/href="\/projects\/13"/g)).toHaveLength(1)
    expect(markup).toMatch(/href="\/projects\/12"[^>]*>my-app<\/a><span[^>]*><span[^>]*> \(<\/span>2<span[^>]*>\)<\/span><\/span>/)
    expect(markup).toMatch(/href="\/projects\/13"[^>]*>my-lib<\/a><span[^>]*><span[^>]*> \(<\/span>1<span[^>]*>\)<\/span><\/span>/)
    expect(markup.indexOf('ship it')).toBeLessThan(markup.indexOf('third'))
    expect(markup.indexOf('third')).toBeLessThan(markup.indexOf('other'))
  })

  it('still shows the project subtitle once when there is a single project', () => {
    const app = { id: 12, name: 'my-app' }
    const markup = render([
      inProgressWorkflowRow({ id: 7, project: app }),
      inProgressWorkflowRow({ id: 8, project: app }),
    ])

    expect(markup.match(/href="\/projects\/12"/g)).toHaveLength(1)
    expect(markup).toMatch(/href="\/projects\/12"[^>]*>my-app<\/a>/)
    expect(markup).toMatch(/href="\/projects\/12"[^>]*>my-app<\/a><span[^>]*><span[^>]*> \(<\/span>2<span[^>]*>\)<\/span><\/span>/)
  })

  it('opens the groups at first, with no summary of the statuses', () => {
    const markup = render([inProgressWorkflowRow({ id: 7, name: 'ship it' })])

    expect(markup).toMatch(/aria-expanded="true"/)
    expect(markup).toMatch(/<div id="[^"]*"><ul[^>]*>.*ship it/)
    expect(markup).not.toContain('hidden=""')
    expect(markup).not.toContain('role="img"')
  })

  it('marks an estimated cost with ~ and unknown calls with +?', () => {
    const markup = render([
      inProgressWorkflowRow({ cost: { kind: 'estimated', usd: 0.5, unknown_calls: 2 } }),
    ])

    expect(markup).toContain('~$0.5000 +?')
  })

  it('keeps the rows in the order given and offers no action', () => {
    const markup = render([
      inProgressWorkflowRow({ id: 2, name: 'second one', status: 'waiting' }),
      inProgressWorkflowRow({ id: 1, name: 'first one', status: 'running' }),
      inProgressWorkflowRow({
        id: 3,
        name: 'third one',
        status: 'stopped',
        stopped: { reason: 'user', at: '2026-09-20T09:00:00Z' },
      }),
    ])

    expect(markup.indexOf('second one')).toBeLessThan(markup.indexOf('first one'))
    expect(markup.indexOf('first one')).toBeLessThan(markup.indexOf('third one'))
    expect(markup).not.toMatch(/<button(?![^>]*aria-controls)/)
  })
})
