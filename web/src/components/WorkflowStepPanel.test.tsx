import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { WorkflowEarlierSession } from '../bindings/WorkflowEarlierSession'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { sessionKeys } from '../lib/api'
import type { StepPanelTab } from '../lib/stepPanelTab'
import type { MainTimeline } from '../lib/useMainTimeline'
import { sessionDetail, workflowItemRow, workflowStepRow } from '../test-data'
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
  onRetry: () => {},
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
  const labels = ['Open terminal', 'Reopen terminal', 'Retry', 'Take over', 'Step done', 'Approve']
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

  it("shows the step's input in full, as plain text", () => {
    const text = '# Idea\n\nRefine **this**\n\n- one\n- two <script>alert(1)</script>\n\n\n  indented'
    const markup = render(workflowStepRow({ input: text }))

    expect(markup).toContain('>Input<')
    expect(markup).toContain(
      '# Idea\n\nRefine **this**\n\n- one\n- two &lt;script&gt;alert(1)&lt;/script&gt;\n\n\n  indented',
    )
    expect(markup).not.toContain('<h1>')
    expect(markup).not.toContain('<strong>this')
    expect(markup).not.toContain('<script')
  })

  it('has no Input block for a step that asks for none', () => {
    expect(render(workflowStepRow({ input: null }))).not.toContain('Input')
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

  it('renders the deliverable as Markdown, its raw HTML as text', () => {
    const markup = render(
      workflowStepRow({
        deliverable: '## Spec\n\nDo **this** <b>bold</b>\n\n<script>alert("deliverable")</script>',
      }),
    )

    expect(markup).toContain('<h2>Spec</h2>')
    expect(markup).toContain('<strong>this</strong>')
    expect(markup).not.toContain('<script')
    expect(markup).not.toContain('<b>')
    expect(markup).toContain('&lt;script&gt;alert(&quot;deliverable&quot;)&lt;/script&gt;')
    expect(markup).toContain('&lt;b&gt;bold&lt;/b&gt;')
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
        ['Reopen terminal', 'Step done'],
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
      [
        'a failed step that can be retried and taken over',
        { status: 'failed', can_retry: true, can_take_over: true },
        ['Retry', 'Take over'],
      ],
      ['a failed step that can only be retried', { status: 'failed', can_retry: true }, ['Retry']],
      ['a failed step that cannot be retried', { status: 'failed', can_retry: false }, []],
      ['a running step', { status: 'running' }, []],
      ['a done step', { status: 'done' }, []],
      ['a done step whose Terminal exited but is still there', { status: 'done', terminal: exited }, []],
    ]

    it.each(cases)('offers, for %s, the right buttons', (_name, overrides, expected) => {
      expect(offered(render(workflowStepRow(overrides)))).toEqual(expected)
    })

    it('disables Retry while a request is on its way', () => {
      const row = workflowStepRow({ status: 'failed', can_retry: true })

      expect(render(row)).not.toMatch(/<button[^>]*disabled=""[^>]*>Retry<\/button>/)
      expect(render(row, { pending: true })).toMatch(/<button[^>]*disabled=""[^>]*>Retry<\/button>/)
    })

    it("shows the server's message when a Retry was refused", () => {
      const markup = render(workflowStepRow({ status: 'failed', can_retry: true }), {
        error: 'resume the workflow first',
      })

      expect(markup).toContain('role="alert"')
      expect(markup).toContain('resume the workflow first')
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

describe('WorkflowStepPanel, earlier sessions', () => {
  const earlier = (overrides: Partial<WorkflowEarlierSession> = {}): WorkflowEarlierSession => ({
    session: { source: 'omp', session_id: 'old-1' },
    started_at: '2026-01-01T10:00:00Z',
    replaced_at: '2026-01-01T10:30:00Z',
    replaced_by: 'retry',
    failure: null,
    ...overrides,
  })

  function renderRow(row: WorkflowStepRow, itemId: string | null = null) {
    return renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel row={row} itemId={itemId} gate={gate} actions={actions} />
      </MemoryRouter>,
    )
  }

  it('lists no earlier sessions of a step that has none', () => {
    expect(renderRow(workflowStepRow())).not.toContain('Earlier sessions')
  })

  it('lists the earlier sessions of a step, each linking to its session page, with what replaced it', () => {
    const markup = renderRow(
      workflowStepRow({
        earlier_sessions: [
          earlier({ session: { source: 'claude-code', session_id: 'old 1' }, replaced_by: 'retry' }),
          earlier({ session: { source: 'omp', session_id: 'old-2' }, replaced_by: 'resume' }),
        ],
      }),
    )

    expect(markup).toContain('Earlier sessions')
    expect(markup).toContain('href="/sessions/claude-code/old%201"')
    expect(markup).toContain('href="/sessions/omp/old-2"')
    expect(markup).toContain('retry')
    expect(markup).toContain('resume')
    expect(markup).toContain(new Date('2026-01-01T10:30:00Z').toLocaleString())
  })

  it('shows the failure a Retry replaced as plain text, and none for a session without one', () => {
    const markup = renderRow(
      workflowStepRow({
        earlier_sessions: [
          earlier({ failure: 'exit code 1 <b>x</b>' }),
          earlier({ session: { source: 'omp', session_id: 'old-2' }, replaced_by: 'resume' }),
        ],
      }),
    )

    expect(markup).toContain('exit code 1 &lt;b&gt;x&lt;/b&gt;')
    expect(markup).not.toContain('<b>')
    expect(markup.match(/Failure:/g)).toHaveLength(1)
  })

  it("lists an item's own earlier sessions, not the step's", () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets' },
      current_item: 't2',
      earlier_sessions: [earlier({ session: { source: 'omp', session_id: 'of-step' } })],
      items: [
        workflowItemRow({
          id: 't1',
          earlier_sessions: [earlier({ session: { source: 'omp', session_id: 'of-t1' } })],
        }),
        workflowItemRow({ id: 't2' }),
      ],
    })

    const first = renderRow(row, 't1')
    expect(first).toContain('href="/sessions/omp/of-t1"')
    expect(first).not.toContain('of-step')
    expect(renderRow(row, 't2')).not.toContain('Earlier sessions')
  })

  it('offers Retry on the failed current item only', () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets' },
      status: 'failed',
      can_retry: true,
      current_item: 't2',
      items: [
        workflowItemRow({ id: 't1', status: 'done' }),
        workflowItemRow({ id: 't2', status: 'failed', failure: 'exit code 1' }),
        workflowItemRow({ id: 't3' }),
      ],
    })

    expect(renderRow(row, 't2')).toContain('>Retry<')
    expect(renderRow(row, 't1')).not.toContain('>Retry<')
    expect(renderRow(row, 't3')).not.toContain('>Retry<')
  })
})

describe('WorkflowStepPanel, an item of a repeated step', () => {
  const items = [
    workflowItemRow({
      id: 't1',
      status: 'done',
      prompt: 'Do ticket 1.',
      deliverable: 'Ticket 1 done.',
      started_at: '2026-01-01T10:00:00Z',
      ended_at: '2026-01-01T10:05:00Z',
      session: { source: 'omp', session_id: 'sess-1' },
    }),
    workflowItemRow({
      id: 't2',
      status: 'waiting',
      prompt: 'Do ticket 2.',
      session: { source: 'omp', session_id: 'sess-2' },
    }),
    workflowItemRow({ id: 't3', prompt: 'Do ticket 3.' }),
  ]
  const repeated = (overrides: Parameters<typeof workflowStepRow>[0] = {}) =>
    workflowStepRow({
      step: { id: 'implement', for_each: 'tickets', gate: true },
      status: 'waiting',
      waiting_for: 'gate',
      current_item: 't2',
      session: { source: 'omp', session_id: 'sess-2' },
      items,
      ...overrides,
    })

  function renderItem(row: WorkflowStepRow, itemId: string, overrides: Partial<StepActionsProps> = {}) {
    return renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel
          row={row}
          itemId={itemId}
          gate={gate}
          actions={{ ...actions, ...overrides }}
        />
      </MemoryRouter>,
    )
  }

  it("shows the item's status, dates, session and deliverable, not the step's", () => {
    const markup = renderItem(repeated({ deliverable: 'The step deliverable.' }), 't1')

    expect(markup).toContain('implement · t1')
    expect(markup).toContain('>done<')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
    expect(markup).toContain(new Date('2026-01-01T10:05:00Z').toLocaleString())
    expect(markup).toContain('href="/sessions/omp/sess-1"')
    expect(markup).toContain('Ticket 1 done.')
    expect(markup).not.toContain('The step deliverable.')
  })

  it('shows its prompt in full as preformatted plain text, never as HTML', () => {
    const prompt = 'Fix <script>alert(1)</script>\nthen\n  indent <b>bold</b>'
    const row = repeated({ items: [workflowItemRow({ id: 't1', prompt })] })

    const markup = renderItem(row, 't1')

    expect(markup).toContain('Prompt')
    expect(markup).toContain('<pre')
    expect(markup).toContain(
      'Fix &lt;script&gt;alert(1)&lt;/script&gt;\nthen\n  indent &lt;b&gt;bold&lt;/b&gt;',
    )
    expect(markup).not.toContain('<script')
    expect(markup).not.toContain('<b>')
  })

  it("shows the item's failure and its taken-over history like a step's", () => {
    const failed = repeated({
      items: [workflowItemRow({ id: 't1', status: 'failed', failure: 'exit code 1 <i>x</i>' })],
    })
    expect(renderItem(failed, 't1')).toContain('Failure')
    expect(renderItem(failed, 't1')).toContain('exit code 1 &lt;i&gt;x&lt;/i&gt;')

    const takenOver = repeated({
      items: [
        workflowItemRow({
          id: 't1',
          status: 'waiting',
          failure: 'exit code 1',
          taken_over_at: '2026-01-01T10:00:00Z',
        }),
      ],
    })
    const markup = renderItem(takenOver, 't1')
    expect(markup).toContain('Failed before takeover: exit code 1')
    expect(markup).toContain('>taken over<')
  })

  it("shows its step's input in the item's panel", () => {
    const markup = renderItem(repeated({ input: 'Refactor the <b>parser</b>.' }), 't3')

    expect(markup).toContain('>Input<')
    expect(markup).toContain('Refactor the &lt;b&gt;parser&lt;/b&gt;.')
  })

  it('has no Input block in the panel of an item whose step asks for none', () => {
    expect(renderItem(repeated({ input: null }), 't3')).not.toContain('Input')
  })

  it('says an item has no session or deliverable yet', () => {
    const markup = renderItem(repeated(), 't3')

    expect(markup).toContain('No session yet')
    expect(markup).toContain('No deliverable yet')
  })

  it("offers the gate and the step's actions on the current item only", () => {
    const row = repeated({
      waiting_for: 'user',
      terminal: { id: 't9', state: 'running' },
      can_take_over: true,
    })

    const current = renderItem(row, 't2')
    expect(offered(current)).toEqual(['Open terminal', 'Take over', 'Step done'])
    expect(current).toContain('The last reply.')

    for (const other of ['t1', 't3']) {
      const markup = renderItem(row, other)
      expect(offered(markup), other).toEqual([])
      expect(markup, other).not.toContain('Deliverable (last reply)')
      expect(markup, other).not.toContain('Terminal</h3>')
    }
  })

  it('asks the gate of the current item only', () => {
    const row = repeated()

    expect(renderItem(row, 't2')).toContain('Approve')
    expect(renderItem(row, 't2')).toContain('Refuse with a comment')
    expect(renderItem(row, 't1')).not.toContain('Approve')
    expect(renderItem(row, 't3')).not.toContain('Refuse')
  })

  it("shows the step's own panel for an item the step does not have", () => {
    const markup = renderItem(repeated(), 'nope')

    expect(markup).toContain('>implement<')
    expect(markup).not.toContain('Prompt')
  })

  it('keeps the step panel for a step shown without an item', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel row={repeated()} gate={gate} actions={actions} />
      </MemoryRouter>,
    )

    expect(markup).toContain('>implement<')
    expect(markup).toContain('Approve')
    expect(markup).not.toContain('Prompt')
  })
})

describe('WorkflowStepPanel, Overview and Session tabs', () => {
  const running = workflowStepRow({
    step: { id: 'implement' },
    status: 'running',
    session: { source: 'omp', session_id: 's1' },
    deliverable: 'The previous deliverable.',
  })
  const ready: MainTimeline = {
    status: 'ready',
    session: sessionDetail().session,
    agentId: 'main',
    entries: [
      { kind: 'prompt', timestamp: null, text: 'Implement the ticket.' },
      { kind: 'reply', timestamp: null, text: 'Writing the failing test first.' },
    ],
  }

  function renderTab(
    row: WorkflowStepRow,
    tab: StepPanelTab | undefined,
    timeline: MainTimeline = ready,
    itemId: string | null = null,
  ) {
    return renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel
          row={row}
          itemId={itemId}
          gate={gate}
          actions={actions}
          tab={tab}
          onSelectTab={() => {}}
          timeline={timeline}
        />
      </MemoryRouter>,
    )
  }

  /** The label of the selected tab. */
  function selectedTab(markup: string): string | undefined {
    return /role="tab" aria-selected="true"[^>]*>([^<]+)</.exec(markup)?.[1]
  }

  it('opens on the Overview tab, which keeps the stats and the deliverable', () => {
    const markup = renderTab(running, undefined)

    expect(markup).toContain('>Overview<')
    expect(markup).toContain('>Session<')
    expect(selectedTab(markup)).toBe('Overview')
    expect(markup).toContain('The previous deliverable.')
    expect(markup).not.toContain('Writing the failing test first.')
  })

  it("shows the session's main-agent Timeline on the Session tab, not the overview", () => {
    const markup = renderTab(running, 'session')

    expect(selectedTab(markup)).toBe('Session')
    expect(markup).toContain('Implement the ticket.')
    expect(markup).toContain('Writing the failing test first.')
    expect(markup).not.toContain('The previous deliverable.')
    // The full session page (agent graph, subagents) stays one click away.
    expect(markup).toContain('href="/sessions/omp/s1"')
  })

  it('says so on the Session tab while the step has no session, or the Archive does not hold it yet', () => {
    expect(renderTab({ ...running, session: null }, 'session', { status: 'missing' })).toContain(
      'No session yet',
    )
    expect(renderTab(running, 'session', { status: 'missing' })).toContain(
      'The session is not in the Archive yet',
    )
    expect(renderTab(running, 'session', { status: 'loading' })).toContain('Loading the session')
    expect(renderTab(running, 'session', { status: 'error' })).toContain(
      'Could not load the session',
    )
  })

  it("links an item's own session on its Session tab", () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets' },
      status: 'running',
      current_item: 't1',
      session: { source: 'omp', session_id: 'item-session' },
      items: [
        workflowItemRow({
          id: 't1',
          status: 'running',
          session: { source: 'omp', session_id: 'item-session' },
        }),
      ],
    })

    const markup = renderTab(row, 'session', ready, 't1')

    expect(markup).toContain('href="/sessions/omp/item-session"')
    expect(markup).toContain('Writing the failing test first.')
  })
})

describe('WorkflowStepPanel, Usage tab', () => {
  /** Two agents: the figures are their sum. */
  function usedBy(cost: number, input: number): SessionDetail {
    const detail = sessionDetail({ total_cost: { kind: 'estimated', usd: cost } })
    const main = detail.session.agents[0]
    detail.session.agents = [
      { ...main, usage: { input, output: 200, cache_read: 3_000, cache_write: 40 }, llm_calls: 3 },
      {
        ...main,
        id: 'sub',
        parent_id: 'main',
        usage: { input: 500, output: 100, cache_read: 1_000, cache_write: 10 },
        llm_calls: 2,
      },
    ]
    return detail
  }

  /** The Usage tab, with the session details the Archive would answer. */
  function renderUsage(
    row: WorkflowStepRow,
    details: Record<string, SessionDetail>,
    itemId: string | null = null,
  ) {
    const client = new QueryClient()
    for (const [sessionId, detail] of Object.entries(details)) {
      client.setQueryData(sessionKeys.detail('omp', sessionId), { found: true, detail })
    }
    return renderToStaticMarkup(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <WorkflowStepPanel
            row={row}
            itemId={itemId}
            gate={gate}
            actions={actions}
            tab="usage"
            onSelectTab={() => {}}
          />
        </MemoryRouter>
      </QueryClientProvider>,
    )
  }

  function field(markup: string, label: string): string {
    const match = new RegExp(`<dt[^>]*>${label}</dt><dd>([^<]*)</dd>`).exec(markup)
    if (match === null) throw new Error(`no field ${label} in ${markup}`)
    return match[1]
  }

  it('offers Overview, Session and Usage, in that order', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel row={workflowStepRow()} gate={gate} actions={actions} />
      </MemoryRouter>,
    )

    const labels = [...markup.matchAll(/role="tab"[^>]*>([^<]+)</g)].map((match) => match[1])
    expect(labels).toEqual(['Overview', 'Session', 'Usage'])
  })

  it("shows the step's cost and tokens, summed over its agents", () => {
    const row = workflowStepRow({
      status: 'done',
      session: { source: 'omp', session_id: 's1' },
    })

    const markup = renderUsage(row, { s1: usedBy(0.5, 1_000) })

    expect(field(markup, 'Cost')).toBe('~$0.5000')
    expect(field(markup, 'Input tokens')).toBe('1.5k')
    expect(field(markup, 'Output tokens')).toBe('300')
    expect(field(markup, 'Cache read tokens')).toBe('4.0k')
    expect(field(markup, 'Cache write tokens')).toBe('50')
    expect(field(markup, 'LLM calls')).toBe('5')
    expect(field(markup, 'Agents')).toBe('2')
    // The Usage tab is the panel's content, not a collapsible section.
    expect(markup).not.toContain('<details')
  })

  it("shows the displayed item's session of a repeated step, the current item's without one", () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets' },
      status: 'running',
      current_item: 't2',
      session: { source: 'omp', session_id: 'sess-2' },
      items: [
        workflowItemRow({ id: 't1', status: 'done', session: { source: 'omp', session_id: 'sess-1' } }),
        workflowItemRow({ id: 't2', status: 'running', session: { source: 'omp', session_id: 'sess-2' } }),
      ],
    })
    const details = { 'sess-1': usedBy(0.1, 1_000), 'sess-2': usedBy(2, 9_000) }

    expect(field(renderUsage(row, details, 't1'), 'Cost')).toBe('~$0.1000')
    expect(field(renderUsage(row, details, 't2'), 'Cost')).toBe('~$2.0000')
    expect(field(renderUsage(row, details, null), 'Cost')).toBe('~$2.0000')
  })

  describe('Elapsed', () => {
    const sessions = { 'sess-1': usedBy(0.1, 1_000), 'sess-2': usedBy(2, 9_000) }
    /** A repeated step whose current item `t2` waits in its Terminal. */
    function waitingInTerminal(state: 'running' | 'exited'): WorkflowStepRow {
      return workflowStepRow({
        step: { id: 'implement', for_each: 'tickets' },
        status: 'waiting',
        waiting_for: 'user',
        current_item: 't2',
        session: { source: 'omp', session_id: 'sess-2' },
        terminal: { id: 'term', state },
        items: [
          workflowItemRow({ id: 't1', status: 'done', session: { source: 'omp', session_id: 'sess-1' } }),
          workflowItemRow({ id: 't2', status: 'waiting', session: { source: 'omp', session_id: 'sess-2' } }),
        ],
      })
    }

    // The sessions started on 2026-01-01: up to now is far more than an hour.
    it('counts up to now while the step runs or its current item waits in a running Terminal', () => {
      const running = workflowStepRow({ status: 'running', session: { source: 'omp', session_id: 'sess-1' } })

      expect(field(renderUsage(running, sessions), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
      expect(field(renderUsage(waitingInTerminal('running'), sessions, 't2'), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
      expect(field(renderUsage(waitingInTerminal('running'), sessions, null), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
    })

    it("shows the session's known duration for another item, or once the Terminal exited", () => {
      expect(field(renderUsage(waitingInTerminal('running'), sessions, 't1'), 'Elapsed')).toBe('5m00s')
      expect(field(renderUsage(waitingInTerminal('exited'), sessions, 't2'), 'Elapsed')).toBe('5m00s')
    })
  })

  it('says a step with no session has none yet', () => {
    const markup = renderUsage(workflowStepRow({ status: 'pending', session: null }), {})

    expect(markup).toContain('No session yet.')
    expect(markup).not.toContain('<dl')
  })

  it('waits for a session the Archive does not hold yet', () => {
    const row = workflowStepRow({ status: 'running', session: { source: 'omp', session_id: 'gone' } })

    const client = new QueryClient()
    client.setQueryData(sessionKeys.detail('omp', 'gone'), { found: false })
    const waiting = renderToStaticMarkup(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <WorkflowStepPanel row={row} gate={gate} actions={actions} tab="usage" />
        </MemoryRouter>
      </QueryClientProvider>,
    )
    expect(waiting).toContain('Waiting for session…')
    expect(waiting).not.toContain('<dl')
  })
})
