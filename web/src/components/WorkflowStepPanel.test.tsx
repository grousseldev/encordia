import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { AgentStats } from '../bindings/AgentStats'
import type { ConflictResolutionState } from '../bindings/ConflictResolutionState'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { StepDiff } from '../bindings/StepDiff'
import type { FileDiff } from '../bindings/FileDiff'
import type { WorkflowEarlierSession } from '../bindings/WorkflowEarlierSession'
import type { WorkflowItemRow } from '../bindings/WorkflowItemRow'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { sessionKeys } from '../lib/api'
import type { StepPanelTab } from '../lib/stepPanelTab'
import type { MainTimeline } from '../lib/useMainTimeline'
import type { LoadedStepDiff } from '../lib/useStepDiff'
import {
  fieldValue,
  fileDiff,
  sessionDetail,
  stepDiff,
  twoAgentDetail,
  unitStats,
  workflowItemRow,
  workflowStepRow,
} from '../test-data'
import type { StepActionsProps } from './StepActions'
import { WorkflowStepPanel } from './WorkflowStepPanel'

const gate = { pending: false, error: null, onApprove: () => {}, onRefuse: () => {} }
const actions: StepActionsProps = {
  preview: { status: 'ready', deliverable: 'The marked deliverable.' },
  pending: false,
  error: null,
  onDone: () => {},
  onReopen: () => {},
  onTakeOver: () => {},
  onRetry: () => {},
}

/** A `QueryClient` holding the session details the Archive would answer for
 * Source `omp` (`null`: a session it does not hold yet). */
function clientWith(details: Record<string, SessionDetail | null> = {}): QueryClient {
  const client = new QueryClient()
  for (const [sessionId, detail] of Object.entries(details)) {
    client.setQueryData(
      sessionKeys.detail('omp', sessionId),
      detail === null ? { found: false } : { found: true, detail },
    )
  }
  return client
}

/** A session whose main agent has a Context size of `tokens`, against a
 * Context window of `window` (`undefined`: the Price table does not know it). */
function gaugeDetail(tokens: number, window?: number): SessionDetail {
  const detail = sessionDetail()
  detail.session.agents[0].context = { tokens, model: 'demo-model', provider: null }
  if (window !== undefined) detail.agent_context_windows = { main: window }
  return detail
}

function render(
  row: WorkflowStepRow,
  overrides: Partial<StepActionsProps> = {},
  client: QueryClient = clientWith(),
) {
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <WorkflowStepPanel row={row} gate={gate} actions={{ ...actions, ...overrides }} />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

/** The panel of `row`, or of its item `itemId`, on its Overview tab. */
function renderRow(
  row: WorkflowStepRow,
  itemId: string | null = null,
  client: QueryClient = clientWith(),
) {
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <WorkflowStepPanel row={row} itemId={itemId} gate={gate} actions={actions} />
      </MemoryRouter>
    </QueryClientProvider>,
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
    const waitingUser = { status: 'waiting', waiting_for: 'user', in_step_terminal: true } as const
    const runningInTerminal = { status: 'running', in_step_terminal: true } as const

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
        'an interactive step whose agent works, its Terminal running',
        { ...runningInTerminal, terminal: running },
        ['Open terminal', 'Step done'],
      ],
      [
        'a step whose agent works, its Terminal exited',
        { ...runningInTerminal, terminal: exited },
        ['Reopen terminal', 'Step done'],
      ],
      [
        'a taken-over step whose agent works, its Terminal closed',
        { ...runningInTerminal, taken_over_at: '2026-01-01T10:00:00Z', terminal: null },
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

    it("shows the server's deliverable, collapsible, above Step done", () => {
      const markup = render(workflowStepRow({ ...waitingUser }))

      expect(markup).toMatch(/<summary[^>]*>Deliverable<\/summary>/)
      expect(markup).toContain('The marked deliverable.')
      expect(markup.indexOf('The marked deliverable.')).toBeLessThan(markup.indexOf('>Step done<'))
    })

    it('says so, with a hint to ask the agent, when the session has no deliverable yet', () => {
      const markup = render(workflowStepRow({ ...waitingUser }), {
        preview: { status: 'ready', deliverable: null },
      })

      expect(markup).toContain('No deliverable yet')
      expect(markup).toContain('Ask the agent for its deliverable')
      expect(offered(markup)).toContain('Step done')
    })

    it('shows no preview when the step does not wait for the user', () => {
      const markup = render(workflowStepRow({ status: 'waiting', waiting_for: 'gate' }))

      expect(markup).not.toMatch(/<summary[^>]*>Deliverable<\/summary>/)
      expect(markup).not.toContain('The marked deliverable.')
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

    it("shows the step's Step warning next to its other facts, and nothing when it has none", () => {
      const markup = render(workflowStepRow({ warning: 'ran with <the> default' }))

      expect(markup).toContain('>Warning<')
      expect(markup).toContain('>ran with &lt;the&gt; default<')
      expect(render(workflowStepRow())).not.toContain('>Warning<')
    })

    it('shows the failure of a taken-over step as history, not as a current error', () => {
      const markup = render(
        workflowStepRow({
          status: 'waiting',
          waiting_for: 'user',
          in_step_terminal: true,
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

  it('offers Retry on the item whose own row says it can be retried', () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets' },
      status: 'failed',
      items: [
        workflowItemRow({ id: 't1', status: 'done' }),
        workflowItemRow({ id: 't2', status: 'failed', failure: 'exit code 1', can_retry: true }),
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
      waiting_for: 'gate',
      prompt: 'Do ticket 2.',
      session: { source: 'omp', session_id: 'sess-2' },
    }),
    workflowItemRow({ id: 't3', prompt: 'Do ticket 3.' }),
  ]
  const repeated = (overrides: Parameters<typeof workflowStepRow>[0] = {}) =>
    workflowStepRow({
      step: { id: 'implement', for_each: 'tickets', gate: true },
      status: 'waiting',
      items,
      ...overrides,
    })

  function renderItem(
    row: WorkflowStepRow,
    itemId: string,
    overrides: Partial<StepActionsProps> = {},
    client: QueryClient = clientWith(),
  ) {
    return renderToStaticMarkup(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <WorkflowStepPanel
            row={row}
            itemId={itemId}
            gate={gate}
            actions={{ ...actions, ...overrides }}
          />
        </MemoryRouter>
      </QueryClientProvider>,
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

  it("shows the item's own Step warning, not its step's, and nothing when it has none", () => {
    const row = repeated({
      items: [workflowItemRow({ id: 't1', warning: 'ran with the default' }), workflowItemRow({ id: 't2' })],
    })

    const warned = renderItem(row, 't1')
    expect(warned).toContain('>Warning<')
    expect(warned).toContain('>ran with the default<')
    expect(renderItem(row, 't2')).not.toContain('>Warning<')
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

  it("shows where a parallel item works: its branch and its worktree path, as plain text", () => {
    const row = repeated({
      items: [
        workflowItemRow({
          id: 't1',
          status: 'failed',
          branch: 'vibetrace/7/t1',
          worktree: '/data/vibetrace/worktrees/7/<t1>',
        }),
      ],
    })

    const markup = renderItem(row, 't1')

    expect(markup).toContain('Branch')
    expect(markup).toContain('vibetrace/7/t1')
    expect(markup).toContain('Worktree')
    expect(markup).toContain('/data/vibetrace/worktrees/7/&lt;t1&gt;')
  })

  it('shows neither branch, worktree nor merge for an item that has none', () => {
    const markup = renderItem(repeated(), 't3')

    expect(markup).not.toContain('Branch')
    expect(markup).not.toContain('Worktree')
    expect(markup).not.toContain('>Merge<')
  })

  it("says how a done parallel item was merged, its worktree and branch removed since", () => {
    const done = (merge: WorkflowItemRow['merge']) =>
      repeated({
        items: [
          workflowItemRow({
            id: 't1',
            status: 'done',
            branch: 'vibetrace/7/t1',
            worktree: '/data/vibetrace/worktrees/7/t1',
            merge,
          }),
        ],
      })

    const merged = renderItem(done({ state: 'merged', commit: 'abcdef1234567890' }), 't1')
    expect(merged).toContain('>Merge<')
    expect(merged).toContain('Merged as')
    expect(merged).toContain('>abcdef1<')
    expect(merged).toContain('title="abcdef1234567890"')
    expect(merged).toContain('vibetrace/7/t1 (removed)')
    expect(merged).toContain('/data/vibetrace/worktrees/7/t1 (removed)')

    const nothing = renderItem(done({ state: 'nothing' }), 't1')
    expect(nothing).toContain('Nothing to merge (no commit)')
    expect(nothing).toContain('vibetrace/7/t1 (removed)')
  })

  it('shows the Conflict resolution of an item with its state, shortened sha and every file, for each state, and none for null', () => {
    const files = ['src/a.rs', 'docs/<b>.md']
    const withConflict = (state: ConflictResolutionState) =>
      repeated({
        items: [
          workflowItemRow({
            id: 't1',
            conflict_resolution: { state, commit: 'abcdef1234567890', files },
          }),
        ],
      })

    for (const state of ['running', 'resolved', 'failed', 'stopped'] as const) {
      const markup = renderItem(withConflict(state), 't1')
      expect(markup).toContain('>Conflict resolution<')
      expect(markup).toContain(`>${state}<`)
      expect(markup).toContain('>abcdef1<')
      expect(markup).toContain('title="abcdef1234567890"')
      expect(markup).toContain('src/a.rs')
      expect(markup).toContain('docs/&lt;b&gt;.md')
    }

    expect(renderItem(repeated(), 't3')).not.toContain('Conflict resolution')
  })

  describe('its own gate and actions', () => {
    const running = { id: 't9', state: 'running' } as const
    const gated = (id: string) =>
      workflowItemRow({ id, status: 'waiting', waiting_for: 'gate', session: { source: 'omp', session_id: `s-${id}` } })

    it("offers each item's actions from its own row, whichever item is the first or last", () => {
      const row = repeated({
        items: [
          workflowItemRow({ id: 't1', status: 'failed', can_retry: true, can_take_over: true }),
          workflowItemRow({ id: 't2', status: 'waiting', waiting_for: 'user', in_step_terminal: true, terminal: running }),
          workflowItemRow({ id: 't3', status: 'waiting', waiting_for: 'user', in_step_terminal: true, terminal: { id: 't8', state: 'exited' } }),
          workflowItemRow({ id: 't4', status: 'done' }),
        ],
      })

      expect(offered(renderItem(row, 't1'))).toEqual(['Retry', 'Take over'])
      const second = renderItem(row, 't2')
      expect(offered(second)).toEqual(['Open terminal', 'Step done'])
      expect(second).toContain('href="/terminals/t9"')
      expect(second).toContain('The marked deliverable.')
      expect(offered(renderItem(row, 't3'))).toEqual(['Reopen terminal', 'Step done'])
      expect(offered(renderItem(row, 't4'))).toEqual([])
      expect(renderItem(row, 't4')).not.toContain('Terminal</h3>')
    })

    it('asks the gate of every item waiting for it, at the same time', () => {
      const row = repeated({ items: [gated('t1'), gated('t2'), workflowItemRow({ id: 't3' })] })

      for (const waiting of ['t1', 't2']) {
        const markup = renderItem(row, waiting)
        expect(markup, waiting).toContain('Approve')
        expect(markup, waiting).toContain('Refuse with a comment')
      }
      expect(renderItem(row, 't3')).not.toContain('Approve')
    })

    it('reads nothing of the repeated step\'s own row: its gate and actions are its items\'', () => {
      const row = repeated({
        status: 'waiting',
        waiting_for: 'gate',
        can_take_over: true,
        can_retry: true,
        terminal: running,
        session: { source: 'omp', session_id: 'of-step' },
        items: [workflowItemRow({ id: 't1' }), workflowItemRow({ id: 't2', status: 'waiting' })],
      })

      for (const id of ['t1', 't2']) {
        const markup = renderItem(row, id)
        expect(offered(markup), id).toEqual([])
        expect(markup, id).not.toContain('Refuse')
        expect(markup, id).not.toContain('of-step')
      }
      // Shown without an item, the repeated step offers no gate or action either.
      const step = renderToStaticMarkup(
        <MemoryRouter>
          <WorkflowStepPanel row={row} gate={gate} actions={actions} />
        </MemoryRouter>,
      )
      expect(offered(step)).toEqual([])
      expect(step).not.toContain('Refuse')
      expect(step).toContain('No session yet')
    })

    it("shows the server's message and disables the buttons while a request is on its way", () => {
      const row = repeated({
        items: [workflowItemRow({ id: 't1', status: 'waiting', waiting_for: 'user', in_step_terminal: true, can_take_over: true })],
      })

      const refused = renderItem(row, 't1', { error: 'a Terminal already runs this session' })
      expect(refused).toContain('a Terminal already runs this session')
      expect(refused).toContain('role="alert"')
      expect(renderItem(row, 't1', { pending: true })).toMatch(/<button[^>]*disabled[^>]*>Step done<\/button>/)
    })

    it("shows a gate's deliverable only for the item shown, with a gate of its own", () => {
      const row = repeated({
        items: [
          { ...gated('t1'), deliverable: 'First report.' },
          { ...gated('t2'), deliverable: 'Second report.' },
        ],
      })

      expect(renderItem(row, 't1')).toContain('First report.')
      expect(renderItem(row, 't1')).not.toContain('Second report.')
    })
  })

  it("shows the step's own panel for an item the step does not have", () => {
    const markup = renderItem(repeated(), 'nope')

    expect(markup).toContain('>implement<')
    expect(markup).not.toContain('Prompt')
  })

  it('shows the step panel, without its items\' gates, for a step shown without an item', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel row={repeated()} gate={gate} actions={actions} />
      </MemoryRouter>,
    )

    expect(markup).toContain('>implement<')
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
    client: QueryClient = clientWith(),
  ) {
    return renderToStaticMarkup(
      <QueryClientProvider client={client}>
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
        </MemoryRouter>
      </QueryClientProvider>,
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

describe('WorkflowStepPanel, Context window gauge', () => {
  const running = workflowStepRow({
    status: 'running',
    session: { source: 'omp', session_id: 's1' },
  })
  /** A repeated step whose items `t1` and `t2` ran sessions `s1` and `s2`. */
  const repeated = workflowStepRow({
    step: { id: 'implement', for_each: 'tickets' },
    status: 'running',
    items: [
      workflowItemRow({ id: 't1', status: 'done', session: { source: 'omp', session_id: 's1' } }),
      workflowItemRow({ id: 't2', status: 'running', session: { source: 'omp', session_id: 's2' } }),
    ],
  })
  const twoDetails = { s1: gaugeDetail(40_000, 200_000), s2: gaugeDetail(100_000, 200_000) }

  /** What the Overview's "Context window" row reads, tags removed; `null`
   * when the row is absent. */
  function gaugeRow(markup: string): string | null {
    const match = /<dt[^>]*>Context window<\/dt><dd>(.*?)<\/dd>/.exec(markup)
    return match === null ? null : match[1].replace(/<[^>]*>/g, '')
  }

  it('shows the main agent\'s Context size against its window, after Session and before Branch, Worktree and Merge', () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets', parallel: true },
      status: 'done',
      items: [
        workflowItemRow({
          id: 't1',
          status: 'done',
          session: { source: 'omp', session_id: 's1' },
          branch: 'vibetrace/t1',
          worktree: '/tmp/wt/t1',
          merge: { state: 'merged', commit: 'abcdef1234567890' },
        }),
      ],
    })

    const markup = renderRow(row, 't1', clientWith({ s1: gaugeDetail(40_000, 200_000) }))

    expect(gaugeRow(markup)).toBe('20% 40.0k/200.0k')
    const gauge = markup.indexOf('>Context window<')
    expect(markup.indexOf('Open the session')).toBeLessThan(gauge)
    expect(gauge).toBeLessThan(markup.indexOf('>Branch<'))
    expect(gauge).toBeLessThan(markup.indexOf('>Worktree<'))
    expect(gauge).toBeLessThan(markup.indexOf('>Merge<'))
  })

  it('shows the size alone when the model\'s window is unknown', () => {
    const markup = renderRow(running, null, clientWith({ s1: gaugeDetail(40_000) }))

    expect(gaugeRow(markup)).toBe('40.0k')
    expect(markup).not.toContain('bg-(--success)')
  })

  it('shows no gauge while the step has no session', () => {
    const row = workflowStepRow({ status: 'pending', session: null })
    const client = clientWith({ s1: gaugeDetail(40_000, 200_000) })

    expect(gaugeRow(renderRow(row, null, client))).toBeNull()
  })

  it('shows no gauge while the Archive does not hold the session, or its detail loads or fails', () => {
    expect(gaugeRow(renderRow(running, null, clientWith({ s1: null })))).toBeNull()
    expect(gaugeRow(renderRow(running, null, clientWith()))).toBeNull()

    const client = clientWith()
    client.getQueryCache().build(client, { queryKey: sessionKeys.detail('omp', 's1') }).setState({
      status: 'error',
      error: new Error('boom'),
    })
    expect(gaugeRow(renderRow(running, null, client))).toBeNull()
  })

  it('shows no stale gauge once a refresh of the session fails', () => {
    const client = clientWith({ s1: gaugeDetail(40_000, 200_000) })
    client
      .getQueryCache()
      .find({ queryKey: sessionKeys.detail('omp', 's1') })
      ?.setState({ status: 'error', error: new Error('boom') })

    expect(gaugeRow(renderRow(running, null, client))).toBeNull()
  })

  it('shows no gauge when the main agent has no Context size', () => {
    expect(gaugeRow(renderRow(running, null, clientWith({ s1: sessionDetail() })))).toBeNull()
  })

  it('shows no gauge, nor an aggregate, for a repeated step shown without an item', () => {
    const markup = renderRow(repeated, null, clientWith(twoDetails))

    expect(gaugeRow(markup)).toBeNull()
    expect(markup).not.toContain('Context window')
  })

  it('shows an item the gauge of its own session', () => {
    expect(gaugeRow(renderRow(repeated, 't1', clientWith(twoDetails)))).toBe('20% 40.0k/200.0k')
    expect(gaugeRow(renderRow(repeated, 't2', clientWith(twoDetails)))).toBe('50% 100.0k/200.0k')
  })

  it.each(['running', 'waiting', 'done', 'failed', 'stopped'] as const)(
    'shows the gauge of a %s step',
    (status) => {
      const client = clientWith({ s1: gaugeDetail(40_000, 200_000) })

      expect(gaugeRow(renderRow({ ...running, status }, null, client))).toBe('20% 40.0k/200.0k')
    },
  )
})

describe('WorkflowStepPanel, Usage tab', () => {
  /** The current sessions of items `t1` and `t2`, told apart by their cost. */
  const itemSessions = {
    'sess-1': twoAgentDetail({ cost: 0.1 }),
    'sess-2': twoAgentDetail({ cost: 2, mainInput: 9_000 }),
  }

  /** The Usage tab, with the session details the Archive would answer
   * (`null`: a session it does not hold yet). */
  function renderUsage(
    row: WorkflowStepRow,
    details: Record<string, SessionDetail | null>,
    itemId: string | null = null,
  ) {
    return renderToStaticMarkup(
      <QueryClientProvider client={clientWith(details)}>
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

  it('shows no Context window gauge, which is in the Overview tab', () => {
    const row = workflowStepRow({
      status: 'done',
      session: { source: 'omp', session_id: 's1' },
      stats: unitStats(),
    })

    const markup = renderUsage(row, { s1: gaugeDetail(40_000, 200_000) })

    expect(markup).not.toContain('Context window')
    expect(fieldValue(markup, 'Step cost')).toContain('$0.5000')
    expect(markup).toContain('>Context curve<')
    expect(fieldValue(markup, 'Peak context size')).toBe('210.0k')
    expect(fieldValue(markup, 'Compactions')).toBe('0')
  })

  it('offers Overview, Session, Usage and Diff, in that order', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel row={workflowStepRow()} gate={gate} actions={actions} />
      </MemoryRouter>,
    )

    const labels = [...markup.matchAll(/role="tab"[^>]*>([^<]+)</g)].map((match) => match[1])
    expect(labels).toEqual(['Overview', 'Session', 'Usage', 'Diff'])
  })

  it("shows the step's cost and tokens, summed over its agents", () => {
    const row = workflowStepRow({
      status: 'done',
      session: { source: 'omp', session_id: 's1' },
    })

    const markup = renderUsage(row, { s1: twoAgentDetail() })

    expect(fieldValue(markup, 'Cost')).toBe('~$0.5000')
    expect(fieldValue(markup, 'Input tokens')).toBe('1.5k')
    expect(fieldValue(markup, 'Output tokens')).toBe('300')
    expect(fieldValue(markup, 'Cache read tokens')).toBe('4.0k')
    expect(fieldValue(markup, 'Cache write tokens')).toBe('50')
    expect(fieldValue(markup, 'LLM calls')).toBe('5')
    expect(fieldValue(markup, 'Agents')).toBe('2')
    // The Usage tab is the panel's content, not a collapsible section.
    expect(markup).not.toContain('<details')
  })

  it("shows the displayed item's session of a repeated step, none without an item", () => {
    const row = workflowStepRow({
      step: { id: 'implement', for_each: 'tickets' },
      status: 'running',
      items: [
        workflowItemRow({ id: 't1', status: 'done', session: { source: 'omp', session_id: 'sess-1' } }),
        workflowItemRow({ id: 't2', status: 'running', session: { source: 'omp', session_id: 'sess-2' } }),
      ],
    })

    expect(fieldValue(renderUsage(row, itemSessions, 't1'), 'Cost')).toBe('~$0.1000')
    expect(fieldValue(renderUsage(row, itemSessions, 't2'), 'Cost')).toBe('~$2.0000')
    expect(renderUsage(row, itemSessions, null)).toContain('No session yet.')
  })

  describe('Step cost', () => {
    const row = (stats: ReturnType<typeof unitStats> | null) =>
      workflowStepRow({ status: 'done', session: { source: 'omp', session_id: 's1' }, stats })

    it("shows the unit's cost, Cache hit rate and the tables by model and by token kind", () => {
      const markup = renderUsage(row(unitStats()), { s1: twoAgentDetail() })

      expect(fieldValue(markup, 'Step cost')).toBe('~$0.5000')
      expect(fieldValue(markup, 'Cache hit rate')).toBe('75.0%')
      // by model: a row per model with its calls, tokens and cost
      expect(markup).toContain('>claude-opus-5-5<')
      expect(markup).toContain('>~$0.4000<')
      expect(markup).toContain('>claude-sonnet-5<')
      expect(markup).toContain('>~$0.1000<')
      // by token kind
      expect(fieldValue(markup, 'Input cost')).toBe('~$0.1000')
      expect(fieldValue(markup, 'Output cost')).toBe('~$0.2500')
      expect(fieldValue(markup, 'Cache read cost')).toBe('~$0.0500')
      expect(fieldValue(markup, 'Cache write cost')).toBe('~$0.1000')
      // nothing unsplit: no row for it
      expect(markup).not.toContain('Unsplit cost')
    })

    it('shows the part of a recorded cost the Source did not split as unsplit', () => {
      const markup = renderUsage(
        row(
          unitStats({
            cost: { kind: 'recorded', usd: 0.5, unknown_calls: 0 },
            cost_by_kind: { input: 0, output: 0, cache_read: 0, cache_write: 0, unsplit: 0.5 },
          }),
        ),
        { s1: twoAgentDetail() },
      )

      expect(fieldValue(markup, 'Unsplit cost')).toBe('$0.5000')
    })

    it('shows a dash for a Cache hit rate with nothing to divide', () => {
      const markup = renderUsage(row(unitStats({ cache_hit_rate: null })), { s1: twoAgentDetail() })

      expect(fieldValue(markup, 'Cache hit rate')).toBe('—')
    })

    it('shows the Elapsed time, the Active time and the Waiting time by cause', () => {
      const markup = renderUsage(
        row(
          unitStats({
            elapsed_ms: 5_400_000,
            active_ms: 30_200,
            waiting: {
              gate_ms: 1_200_000,
              user_ms: 600_000,
              queue_ms: 0,
              stopped_ms: 60_000,
              other_ms: 3_509_800,
              not_recorded_ms: 0,
            },
          }),
        ),
        { s1: twoAgentDetail() },
      )

      expect(fieldValue(markup, 'Elapsed time')).toBe('1h30m')
      expect(fieldValue(markup, 'Active time')).toBe('30s')
      expect(fieldValue(markup, 'Waiting time')).toBe('1h29m')
      expect(fieldValue(markup, 'Gate')).toBe('20m00s')
      expect(fieldValue(markup, 'User')).toBe('10m00s')
      expect(fieldValue(markup, 'Stopped')).toBe('1m00s')
      expect(fieldValue(markup, 'Other')).toBe('58m29s')
      // a cause with no time has no row
      expect(markup).not.toContain('>Queue<')
      expect(markup).not.toContain('Not recorded')
    })

    it('shows the whole Waiting time of a workflow from before 7b as not recorded', () => {
      const markup = renderUsage(
        row(
          unitStats({
            elapsed_ms: 600_000,
            active_ms: 120_000,
            waiting: {
              gate_ms: 0,
              user_ms: 0,
              queue_ms: 0,
              stopped_ms: 0,
              other_ms: 0,
              not_recorded_ms: 480_000,
            },
          }),
        ),
        { s1: twoAgentDetail() },
      )

      expect(fieldValue(markup, 'Waiting time')).toBe('8m00s')
      expect(fieldValue(markup, 'Not recorded')).toBe('8m00s')
      expect(markup).not.toContain('>Gate<')
      expect(markup).not.toContain('>Other<')
    })

    it('shows the Rework cost and the failures, retries, takeovers and gate refusals', () => {
      const markup = renderUsage(
        row(
          unitStats({
            rework_cost: { kind: 'estimated', usd: 0.0543, unknown_calls: 0 },
            failures: 2,
            retries: 1,
            takeovers: 1,
            gate_refusals: 3,
          }),
        ),
        { s1: twoAgentDetail() },
      )

      expect(fieldValue(markup, 'Rework cost')).toBe('~$0.0543')
      expect(fieldValue(markup, 'Failures')).toBe('2')
      expect(fieldValue(markup, 'Retries')).toBe('1')
      expect(fieldValue(markup, 'Takeovers')).toBe('1')
      expect(fieldValue(markup, 'Gate refusals')).toBe('3')
    })

    it('shows a zero count as 0, not as missing', () => {
      const markup = renderUsage(row(unitStats({ failures: 0, gate_refusals: 0 })), { s1: twoAgentDetail() })

      expect(fieldValue(markup, 'Failures')).toBe('0')
      expect(fieldValue(markup, 'Gate refusals')).toBe('0')
    })

    it('shows the Conflict resolutions of the unit, 0 included', () => {
      const resolved = renderUsage(row(unitStats({ conflict_resolutions: 2 })), { s1: twoAgentDetail() })
      const none = renderUsage(row(unitStats({ conflict_resolutions: 0 })), { s1: twoAgentDetail() })

      expect(fieldValue(resolved, 'Conflict resolutions')).toBe('2')
      expect(fieldValue(none, 'Conflict resolutions')).toBe('0')
    })

    it('shows the Rework cost and the gate refusals of a workflow from before 7b as not recorded', () => {
      const markup = renderUsage(row(unitStats({ rework_cost: null, gate_refusals: null, failures: 1 })), {
        s1: twoAgentDetail(),
      })

      expect(fieldValue(markup, 'Rework cost')).toBe('not recorded')
      expect(fieldValue(markup, 'Gate refusals')).toBe('not recorded')
      // what the Archive did record stays shown
      expect(fieldValue(markup, 'Failures')).toBe('1')
    })

    it('marks a cost with unknown calls +? and explains it in a tooltip', () => {
      const markup = renderUsage(
        row(
          unitStats({
            cost: { kind: 'estimated', usd: 0.5, unknown_calls: 2 },
            by_model: [
              {
                model: 'mystery-model',
                provider: null,
                llm_calls: 2,
                usage: { input: 10, output: 0, cache_read: 0, cache_write: 0 },
                cost: { kind: 'unknown', usd: null, unknown_calls: 2 },
              },
            ],
          }),
        ),
        { s1: twoAgentDetail() },
      )

      const title =
        '2 LLM calls of a model the price history does not know are missing from this cost'
      expect(markup).toContain(`<span title="${title}">~$0.5000 +?</span>`)
      // a model whose every call is unknown shows $? alone, no mark
      expect(markup).toContain('>$?<')
    })

    it('shows nothing of it for a unit that has not started (stats null)', () => {
      const markup = renderUsage(row(null), { s1: twoAgentDetail() })

      expect(markup).not.toContain('Step cost')
    })

    it("shows the item's own figures, not the step's", () => {
      const step = workflowStepRow({
        step: { id: 'implement', for_each: 'tickets' },
        status: 'running',
        stats: unitStats({ cost: { kind: 'estimated', usd: 2.1, unknown_calls: 0 } }),
        items: [
          workflowItemRow({
            id: 't1',
            status: 'done',
            session: { source: 'omp', session_id: 'sess-1' },
            stats: unitStats({ cost: { kind: 'estimated', usd: 0.1, unknown_calls: 0 } }),
          }),
          workflowItemRow({
            id: 't2',
            status: 'running',
            session: { source: 'omp', session_id: 'sess-2' },
            stats: unitStats({ cost: { kind: 'estimated', usd: 2, unknown_calls: 0 } }),
          }),
        ],
      })

      expect(fieldValue(renderUsage(step, itemSessions, 't1'), 'Step cost')).toBe('~$0.1000')
      expect(fieldValue(renderUsage(step, itemSessions, 't2'), 'Step cost')).toBe('~$2.0000')
    })

    it('shows a repeated step\'s total with the detail per item, with no session of its own', () => {
      const step = workflowStepRow({
        step: { id: 'implement', for_each: 'tickets' },
        status: 'running',
        stats: unitStats({
          cost: { kind: 'estimated', usd: 2.1, unknown_calls: 1 },
          cache_hit_rate: 0.5,
        }),
        items: [
          workflowItemRow({
            id: 't1',
            status: 'done',
            stats: unitStats({
              cost: { kind: 'recorded', usd: 0.1, unknown_calls: 0 },
              cache_hit_rate: 0.25,
            }),
          }),
          workflowItemRow({
            id: 't2',
            status: 'running',
            stats: unitStats({ cost: { kind: 'estimated', usd: 2, unknown_calls: 1 } }),
          }),
          workflowItemRow({ id: 't3', status: 'pending', stats: null }),
        ],
      })

      const markup = renderUsage(step, {}, null)

      expect(markup).toContain('<dt class="text-neutral-500">Step cost</dt><dd><span title=')
      expect(markup).toContain('>~$2.1000 +?</span>')
      expect(markup).toContain('>Per item<')
      const rows = [...markup.matchAll(/<tr[^>]*data-item="([^"]+)"[^>]*>(.*?)<\/tr>/g)].map(
        (match) => [match[1], match[2].replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim()],
      )
      // an item that never started has no figures and no row
      expect(rows.map(([id]) => id)).toEqual(['t1', 't2'])
      expect(rows[0][1]).toContain('$0.1000')
      expect(rows[0][1]).toContain('25.0%')
      expect(rows[1][1]).toContain('~$2.0000 +?')
      expect(markup).not.toContain('No session yet.')
    })
  })

  describe('context curve', () => {
    const agentStats: AgentStats = {
      by_model: [],
      cost_by_kind: { input: 0, output: 0, cache_read: 0, cache_write: 0, unsplit: 0 },
      cache_hit_rate: null,
      active_ms: 0,
      span_ms: null,
      peak_context: 152_008,
      compactions: 2,
      compaction_times: ['2026-01-01T10:02:00Z', '2026-01-01T10:04:00Z'],
      context_points: [
        { at: '2026-01-01T10:00:10Z', tokens: 150_000, window: 200_000 },
        { at: '2026-01-01T10:05:10Z', tokens: 9_000, window: 1_000_000 },
      ],
    }
    const row = workflowStepRow({
      status: 'done',
      session: { source: 'omp', session_id: 's1' },
      stats: unitStats({
        cost: { kind: 'recorded', usd: 1, unknown_calls: 0 },
        by_model: [],
        cost_by_kind: agentStats.cost_by_kind,
        cache_hit_rate: null,
        peak_context: 210_000,
      }),
    })

    it("shows the unit's Peak context size and the main agent's compactions", () => {
      const detail = twoAgentDetail()
      detail.agent_stats = { main: agentStats }

      const markup = renderUsage(row, { s1: detail })

      expect(fieldValue(markup, 'Peak context size')).toBe('210.0k')
      expect(fieldValue(markup, 'Compactions')).toBe('2')
    })

    it('offers the main agent, then each subagent, on the curve', () => {
      const detail = twoAgentDetail()
      detail.agent_stats = { main: agentStats }

      const markup = renderUsage(row, { s1: detail })

      const options = [...markup.matchAll(/<option[^>]*value="([^"]*)"[^>]*>([^<]*)</g)].map((match) => [
        match[1],
        match[2],
      ])
      expect(options).toEqual([
        ['main', 'Main agent'],
        ['sub', 'sub'],
      ])
    })

    it('shows no Peak context size for a unit that has no sized call', () => {
      const quiet = workflowStepRow({
        ...row,
        stats: { ...row.stats!, peak_context: null },
      })

      const markup = renderUsage(quiet, { s1: twoAgentDetail() })

      expect(fieldValue(markup, 'Peak context size')).toBe('—')
      expect(fieldValue(markup, 'Compactions')).toBe('0')
    })
  })

  describe('Elapsed', () => {
    /** A repeated step whose item `t2` waits in its Terminal. */
    function waitingInTerminal(state: 'running' | 'exited'): WorkflowStepRow {
      return workflowStepRow({
        step: { id: 'implement', for_each: 'tickets' },
        status: 'waiting',
        items: [
          workflowItemRow({ id: 't1', status: 'done', session: { source: 'omp', session_id: 'sess-1' } }),
          workflowItemRow({
            id: 't2',
            status: 'waiting',
            waiting_for: 'user',
            in_step_terminal: true,
            terminal: { id: 'term', state },
            session: { source: 'omp', session_id: 'sess-2' },
          }),
        ],
      })
    }

    // The sessions started on 2026-01-01: up to now is far more than an hour.
    it('counts up to now while the step runs or an item waits in a running Terminal', () => {
      const running = workflowStepRow({ status: 'running', session: { source: 'omp', session_id: 'sess-1' } })

      expect(fieldValue(renderUsage(running, itemSessions), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
      expect(fieldValue(renderUsage(waitingInTerminal('running'), itemSessions, 't2'), 'Elapsed')).toMatch(
        /^\d+h\d{2}m$/,
      )
    })

    it("shows the session's known duration for another item, or once the Terminal exited", () => {
      expect(fieldValue(renderUsage(waitingInTerminal('running'), itemSessions, 't1'), 'Elapsed')).toBe('7m30s')
      expect(fieldValue(renderUsage(waitingInTerminal('exited'), itemSessions, 't2'), 'Elapsed')).toBe('7m30s')
    })
  })

  it('says a step with no session has none yet', () => {
    const markup = renderUsage(workflowStepRow({ status: 'pending', session: null }), {})

    expect(markup).toContain('No session yet.')
    expect(markup).not.toContain('<dl')
  })

  it('waits for a session the Archive does not hold yet', () => {
    const row = workflowStepRow({ status: 'running', session: { source: 'omp', session_id: 'gone' } })

    const markup = renderUsage(row, { gone: null })

    expect(markup).toContain('Waiting for session…')
    expect(markup).not.toContain('<dl')
  })
})

describe('WorkflowStepPanel, Diff tab', () => {
  const row = workflowStepRow({ step: { id: 'implement' }, status: 'running' })
  const repeated = workflowStepRow({
    step: { id: 'implement', for_each: 'tickets' },
    status: 'running',
    items: [workflowItemRow({ id: 't1', status: 'running' })],
  })

  function renderDiff(diff: LoadedStepDiff, unit: WorkflowStepRow = row, itemId: string | null = null) {
    return renderToStaticMarkup(
      <MemoryRouter>
        <WorkflowStepPanel
          row={unit}
          itemId={itemId}
          gate={gate}
          actions={actions}
          tab="diff"
          onSelectTab={() => {}}
          diff={diff}
        />
      </MemoryRouter>,
    )
  }
  function ready(diff: StepDiff, refreshing = false): LoadedStepDiff {
    return { status: 'ready', diff, refreshing, refresh: () => {} }
  }
  /** The glyph span of a file, by its tooltip. */
  function glyph(markup: string, title: string): { text: string; classes: string } {
    const match = new RegExp(`<span class="([^"]*)" title="${title}">([^<]*)</span>`).exec(markup)
    if (match === null) throw new Error(`no ${title} glyph in ${markup}`)
    return { text: match[2], classes: match[1] }
  }

  it('selects the Diff tab and shows nothing of the other tabs', () => {
    const markup = renderDiff(ready(stepDiff()))

    expect(/role="tab" aria-selected="true"[^>]*>([^<]+)</.exec(markup)?.[1]).toBe('Diff')
    expect(markup).not.toContain('No deliverable yet')
  })

  it('says a live diff is live, with its file count and totals', () => {
    const files = [
      fileDiff({ path: 'a.rs', additions: 3, deletions: 1 }),
      fileDiff({ path: 'b.rs', additions: 2, deletions: 4 }),
    ]

    const markup = renderDiff(ready(stepDiff({ state: 'live' }, files)))

    expect(markup).toContain('>Live<')
    expect(markup).not.toContain('>Frozen<')
    expect(markup).toContain('2 files, +5 −5')
  })

  it('says a frozen diff is frozen, and counts one file in the singular', () => {
    const markup = renderDiff(ready(stepDiff({ state: 'frozen' })))

    expect(markup).toContain('>Frozen<')
    expect(markup).toContain('1 file, +1 −1')
  })

  it('shows the reason of an unavailable diff instead of files', () => {
    const unavailable = stepDiff({ state: 'unavailable', reason: 'not a git repository' }, [])

    const markup = renderDiff(ready(unavailable))

    expect(markup).toContain('not a git repository')
    expect(markup).not.toContain('>Live<')
    expect(markup).not.toContain('>Frozen<')
    expect(markup).not.toContain('file')
  })

  it('says so while loading, on an error, and when the unit is gone', () => {
    expect(renderDiff({ status: 'loading' })).toContain('Loading the diff')
    expect(renderDiff({ status: 'error' })).toContain('Could not load the diff')
    expect(renderDiff({ status: 'missing' })).toContain('no longer')
  })

  it('names every other step that worked in the directory, with its item if any', () => {
    const overlaps = [
      { step_id: 'lint', item_id: null },
      { step_id: 'implement', item_id: 't2' },
    ]

    const markup = renderDiff(ready(stepDiff({ overlaps })))

    expect(markup).toContain(
      'Step &quot;lint&quot; also worked in this directory during this step: its changes may appear here.',
    )
    expect(markup).toContain(
      'Step &quot;implement&quot; (item &quot;t2&quot;) also worked in this directory during this step: its changes may appear here.',
    )
  })

  it('shows no banner without overlaps, and the banner for an unavailable diff too', () => {
    expect(renderDiff(ready(stepDiff()))).not.toContain('also worked')
    const unavailable = stepDiff(
      { state: 'unavailable', reason: 'no diff', overlaps: [{ step_id: 'lint', item_id: null }] },
      [],
    )
    expect(renderDiff(ready(unavailable))).toContain('also worked')
  })

  it('collapses a file above 400 changed lines, and keeps one of 400 open', () => {
    const files = [
      fileDiff({ path: 'small.rs', additions: 200, deletions: 200 }),
      fileDiff({ path: 'lock.json', additions: 300, deletions: 101 }),
    ]

    const markup = renderDiff(ready(stepDiff({}, files)))
    const blocks = markup.split('<details')

    expect(blocks).toHaveLength(3)
    expect(blocks[1]).toMatch(/^ open=""/)
    expect(blocks[1]).toContain('small.rs')
    expect(blocks[2]).not.toMatch(/^ open=""/)
    expect(blocks[2]).toContain('lock.json')
  })

  it('draws a colored glyph with a tooltip for each status', () => {
    const statuses = [
      ['added', '+', 'text-green-'],
      ['modified', '●', 'text-yellow-'],
      ['deleted', '−', 'text-red-'],
      ['renamed', '→', 'text-blue-'],
    ] as const
    const files = statuses.map(([status]) => fileDiff({ path: `${status}.rs`, status }))

    const markup = renderDiff(ready(stepDiff({}, files)))

    for (const [status, text, color] of statuses) {
      const found = glyph(markup, status)
      expect(found.text, status).toBe(text)
      expect(found.classes, status).toContain(color)
    }
  })

  it('shows a rename as old → new, and its content changes', () => {
    const renamed = fileDiff({
      path: 'src/new name.rs',
      old_path: 'src/old.rs',
      status: 'renamed',
      patch: '@@ -1 +1 @@\n-before\n+after\n',
    })

    const markup = renderDiff(ready(stepDiff({}, [renamed])))

    expect(markup).toContain('src/old.rs → src/new name.rs')
    expect(markup).toContain('after')
  })

  it('shows a binary file as "binary", without content', () => {
    const binary = fileDiff({ path: 'logo.png', binary: true, additions: 0, deletions: 0, patch: '' })

    const markup = renderDiff(ready(stepDiff({}, [binary])))

    expect(markup).toContain('logo.png')
    expect(markup).toContain('>binary<')
  })

  it('colors added lines green, deleted red and hunk headers muted, and never renders HTML', () => {
    const file = fileDiff({
      additions: 1,
      deletions: 1,
      patch: '@@ -1,2 +1,2 @@\n context\n-gone <b>x</b>\n+new <script>alert(1)</script>\n',
    })

    const markup = renderDiff(ready(stepDiff({}, [file])))

    expect(markup).toMatch(/<div class="[^"]*text-neutral-500[^"]*">@@ -1,2 \+1,2 @@<\/div>/)
    expect(markup).toMatch(/<div class="[^"]*text-red-[^"]*">-gone &lt;b&gt;x&lt;\/b&gt;<\/div>/)
    expect(markup).toMatch(/<div class="[^"]*text-green-[^"]*">\+new &lt;script&gt;/)
    expect(markup).toMatch(/<div class="[^"]*">\s*context<\/div>/)
    expect(markup).not.toContain('<script')
    expect(markup).not.toContain('<b>')
  })

  it('has a Refresh button, disabled while a refetch runs', () => {
    expect(renderDiff(ready(stepDiff()))).toMatch(/<button[^>]*>Refresh<\/button>/)
    expect(renderDiff(ready(stepDiff()))).not.toContain('disabled=""')
    expect(renderDiff(ready(stepDiff(), true))).toMatch(/<button[^>]*disabled=""[^>]*>Refresh<\/button>/)
  })

  it('asks to select an item for a repeated step shown without one, and shows an item its own diff', () => {
    expect(renderDiff(ready(stepDiff()), repeated, null)).toContain('Select an item')

    const markup = renderDiff(ready(stepDiff()), repeated, 't1')

    expect(markup).not.toContain('Select an item')
    expect(markup).toContain('>Live<')
  })

  it('says the items are not known yet for a repeated step whose items are not frozen', () => {
    const unfrozen = workflowStepRow({ step: { id: 'implement', for_each: 'tickets' }, items: null })

    expect(renderDiff({ status: 'missing' }, unfrozen)).toContain('No items yet')
  })

  describe('Preview button', () => {
    function renderWithBlobs(files: FileDiff[], unit: WorkflowStepRow = row, itemId: string | null = null) {
      return renderToStaticMarkup(
        <MemoryRouter>
          <WorkflowStepPanel
            row={unit}
            itemId={itemId}
            gate={gate}
            actions={actions}
            tab="diff"
            onSelectTab={() => {}}
            diff={ready(stepDiff({}, files))}
            loadBlob={() => Promise.resolve({ content: '# Full\n', reason: null })}
          />
        </MemoryRouter>,
      )
    }
    const previews = (markup: string) => markup.match(/>Preview<\/button>/g)?.length ?? 0

    it('is on an added, a modified and a renamed Markdown file, of a step and of an item', () => {
      const files = (['added', 'modified', 'renamed'] as const).map((status) =>
        fileDiff({ path: `${status}.md`, status }),
      )

      expect(previews(renderWithBlobs(files))).toBe(3)
      expect(previews(renderWithBlobs(files, repeated, 't1'))).toBe(3)
    })

    it('is absent from a deleted .md, a binary .md, a .txt and a .mdx', () => {
      const files = [
        fileDiff({ path: 'gone.md', status: 'deleted' }),
        fileDiff({ path: 'img.md', binary: true, additions: 0, deletions: 0, patch: '' }),
        fileDiff({ path: 'notes.txt' }),
        fileDiff({ path: 'page.mdx' }),
      ]

      expect(previews(renderWithBlobs(files))).toBe(0)
    })

    it('sits in the summary row, between the path and the +a −d totals', () => {
      const file = fileDiff({ path: 'plan.md', additions: 4, deletions: 2 })

      const summary = /<summary[^>]*>(.*?)<\/summary>/s.exec(renderWithBlobs([file]))?.[1] ?? ''

      const at = (text: string) => summary.indexOf(text)
      expect(at('plan.md')).toBeLessThan(at('>Preview<'))
      expect(at('>Preview<')).toBeLessThan(at('+4 −2'))
    })

    it('is not offered when the diff has no way to load a blob', () => {
      const markup = renderDiff(ready(stepDiff({}, [fileDiff({ path: 'plan.md' })])))

      expect(previews(markup)).toBe(0)
    })

    it('does not open the modal until it is clicked', () => {
      expect(renderWithBlobs([fileDiff({ path: 'plan.md' })])).not.toContain('role="dialog"')
    })
  })
})
