import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { workflowStepRow } from '../test-data'
import type { StepActionsProps } from './StepActions'
import { WorkflowStepPanel } from './WorkflowStepPanel'

const gate = { pending: false, error: null, onApprove: () => {}, onRefuse: () => {} }
const actions: StepActionsProps = {
  preview: { status: 'ready', reply: 'The last reply.' },
  pending: false,
  error: null,
  onDone: () => {},
  onReopen: () => {},
  onTakeOver: () => {},
}

function render(row: WorkflowStepRow, overrides: Partial<StepActionsProps> = {}) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <WorkflowStepPanel row={row} gate={gate} actions={{ ...actions, ...overrides }} />
    </MemoryRouter>,
  )
}

/** The labels of the panel's action buttons and links, among the five the
 * ticket names, in the order they appear. */
function offered(markup: string): string[] {
  const labels = ['Open terminal', 'Reopen terminal', 'Take over', 'Step done', 'Approve']
  return labels
    .filter((label) => markup.includes(`>${label}<`))
    .sort((a, b) => markup.indexOf(`>${a}<`) - markup.indexOf(`>${b}<`))
}

describe('WorkflowStepPanel', () => {
  it('shows the step, its status and its dates', () => {
    const markup = render(
      workflowStepRow({
        step: { id: 'implement' },
        status: 'done',
        started_at: '2026-01-01T10:00:00Z',
        ended_at: '2026-01-01T10:05:00Z',
      }),
    )

    expect(markup).toContain('>implement<')
    expect(markup).toContain('>done<')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
    expect(markup).toContain(new Date('2026-01-01T10:05:00Z').toLocaleString())
  })

  it("links the step's session to its page", () => {
    const markup = render(
      workflowStepRow({ session: { source: 'claude-code', session_id: 'abc-123' } }),
    )

    expect(markup).toContain('href="/sessions/claude-code/abc-123"')
  })

  it('says the step has no session while it has none', () => {
    const markup = render(workflowStepRow({ session: null }))

    expect(markup).toContain('No session yet')
    expect(markup).not.toContain('href="/sessions')
  })

  it('renders the deliverable as preformatted plain text, never as HTML', () => {
    const markup = render(
      workflowStepRow({ deliverable: 'Spec:\n<script>alert("deliverable")</script> <b>bold</b>' }),
    )

    expect(markup).not.toContain('<script')
    expect(markup).not.toContain('<b>')
    expect(markup).toContain('&lt;script&gt;alert(&quot;deliverable&quot;)&lt;/script&gt;')
    expect(markup).toContain('&lt;b&gt;bold&lt;/b&gt;')
    expect(markup).toContain('<pre')
    expect(markup).toContain('Spec:\n')
  })

  it('renders the failure reason as plain text, never as HTML', () => {
    const markup = render(
      workflowStepRow({ status: 'failed', failure: 'exit code 1 <img src=x onerror=alert(1)>' }),
    )

    expect(markup).not.toContain('<img')
    expect(markup).toContain('exit code 1 &lt;img src=x onerror=alert(1)&gt;')
  })

  it('says so when there is no deliverable yet and shows no failure section for a step that did not fail', () => {
    const markup = render(workflowStepRow({ status: 'running', deliverable: null, failure: null }))

    expect(markup).toContain('No deliverable yet')
    expect(markup).not.toContain('Failure')
  })

  it('offers the gate next to the deliverable of a waiting step only', () => {
    const waiting = render(workflowStepRow({ status: 'waiting', waiting_for: 'gate', deliverable: 'The spec.' }))

    expect(waiting).toContain('The spec.')
    expect(waiting).toContain('Approve')
    expect(waiting).toContain('Refuse with a comment')
    // The deliverable is read before the decision.
    expect(waiting.indexOf('The spec.')).toBeLessThan(waiting.indexOf('Approve'))

    for (const status of ['pending', 'running', 'done', 'failed', 'stopped'] as const) {
      const markup = render(workflowStepRow({ status, deliverable: 'The spec.' }))

      expect(markup, status).not.toContain('Approve')
      expect(markup, status).not.toContain('Refuse')
    }
  })

  describe('actions', () => {
    const running = { id: 't1', state: 'running' } as const
    const exited = { id: 't1', state: 'exited' } as const
    const waitingUser = { status: 'waiting', waiting_for: 'user' } as const

    const cases: [string, Parameters<typeof workflowStepRow>[0], string[]][] = [
      [
        'an interactive step waiting for the user, its Terminal running',
        { ...waitingUser, terminal: running },
        ['Open terminal', 'Step done'],
      ],
      [
        'a step waiting for the user, its Terminal exited',
        { ...waitingUser, terminal: exited },
        ['Open terminal', 'Reopen terminal', 'Step done'],
      ],
      [
        'a step waiting for the user, its Terminal closed',
        { ...waitingUser, terminal: null },
        ['Reopen terminal', 'Step done'],
      ],
      [
        'a failed autonomous step that can be taken over',
        { status: 'failed', can_take_over: true },
        ['Take over'],
      ],
      [
        'an autonomous step waiting for its gate that can be taken over',
        { status: 'waiting', waiting_for: 'gate', can_take_over: true },
        ['Take over', 'Approve'],
      ],
      ['an autonomous step waiting for its gate', { status: 'waiting', waiting_for: 'gate' }, ['Approve']],
      [
        'a taken-over step waiting for the user, its Terminal running',
        { ...waitingUser, taken_over_at: '2026-01-01T10:00:00Z', terminal: running },
        ['Open terminal', 'Step done'],
      ],
      ['a running step', { status: 'running' }, []],
      ['a done step', { status: 'done' }, []],
      ['a done step whose Terminal is still there', { status: 'done', terminal: exited }, ['Open terminal']],
    ]

    it.each(cases)('offers, for %s, the right buttons', (_name, overrides, expected) => {
      expect(offered(render(workflowStepRow(overrides)))).toEqual(expected)
    })

    it('links Open terminal to the step Terminal page', () => {
      const markup = render(workflowStepRow({ ...waitingUser, terminal: { id: 't 1', state: 'running' } }))

      expect(markup).toContain('href="/terminals/t%201"')
    })

    it('shows the last reply, collapsible, above Step done', () => {
      const markup = render(workflowStepRow({ ...waitingUser }))

      expect(markup).toContain('Deliverable (last reply)')
      expect(markup).toContain('The last reply.')
      expect(markup.indexOf('The last reply.')).toBeLessThan(markup.indexOf('>Step done<'))
    })

    it('shows no last-reply preview when the step does not wait for the user', () => {
      const markup = render(workflowStepRow({ status: 'waiting', waiting_for: 'gate' }))

      expect(markup).not.toContain('Deliverable (last reply)')
    })

    it("shows the server's message next to the buttons and disables them while a request is on its way", () => {
      const row = workflowStepRow({ ...waitingUser, can_take_over: true })

      const refused = render(row, { error: 'a Terminal already runs this session' })
      expect(refused).toContain('a Terminal already runs this session')
      expect(refused).toContain('role="alert"')

      const pending = render(row, { pending: true })
      expect(pending).toMatch(/<button[^>]*disabled[^>]*>Step done<\/button>/)
      expect(pending).toMatch(/<button[^>]*disabled[^>]*>Take over<\/button>/)
      expect(render(row)).not.toContain('role="alert"')
    })

    it('shows a taken over badge in the panel only once the step was taken over', () => {
      expect(render(workflowStepRow({ taken_over_at: '2026-01-01T10:00:00Z' }))).toContain(
        '>taken over<',
      )
      expect(render(workflowStepRow())).not.toContain('taken over')
    })

    it('shows the failure of a taken-over step as history, not as a current error', () => {
      const markup = render(
        workflowStepRow({
          status: 'waiting',
          waiting_for: 'user',
          failure: 'exit code 1',
          taken_over_at: '2026-01-01T10:00:00Z',
        }),
      )

      expect(markup).toContain('Failed before takeover: exit code 1')
      expect(markup).not.toContain('text-red-700')
      expect(markup).not.toContain('>Failure<')
    })
  })
})
