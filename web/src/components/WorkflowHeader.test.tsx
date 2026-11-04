import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { WorkflowDetail } from '../bindings/WorkflowDetail'
import { fieldValue, workflowDetail, workflowItemRow, workflowStats, workflowStepRow } from '../test-data'
import { WorkflowHeader, type WorkflowHeaderProps } from './WorkflowHeader'

function render(
  workflow: WorkflowDetail,
  stop: Partial<WorkflowHeaderProps['stop']> = {},
  resume: Partial<WorkflowHeaderProps['resume']> = {},
  cancel: Partial<WorkflowHeaderProps['cancel']> = {},
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <WorkflowHeader
        workflow={workflow}
        projectLabel="my-app"
        stop={{ pending: false, error: null, onStop: () => {}, ...stop }}
        resume={{ pending: false, error: null, onResume: () => {}, ...resume }}
        cancel={{ pending: false, error: null, onCancel: async () => true, onReset: () => {}, ...cancel }}
      />
    </MemoryRouter>,
  )
}

describe('WorkflowHeader', () => {
  it('shows the name, the directory, the status and the start date', () => {
    const markup = render(
      workflowDetail({
        name: 'Release 1.2',
        cwd: '/Users/demo/code/my-app-feat-x',
        status: 'running',
        started_at: '2026-01-01T10:00:00Z',
      }),
    )

    expect(markup).toContain('>Release 1.2<')
    expect(markup).toContain('/Users/demo/code/my-app-feat-x')
    expect(markup).toContain('>running<')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
  })

  it.each(['running', 'waiting', 'stopped', 'failed', 'done', 'cancelled'] as const)(
    'puts a closed "Copy cd command" button right after the directory of a %s Workflow',
    (status) => {
      const markup = render(workflowDetail({ status, cwd: '/Users/demo/code/my-app-feat-x' }))

      expect(markup).toMatch(
        /Directory <span class="font-mono text-xs">\/Users\/demo\/code\/my-app-feat-x<\/span>.*?<button[^>]*aria-label="Copy cd command"[^>]*aria-expanded="false"/,
      )
      expect(markup).not.toContain('cd /Users/demo')
      expect(markup).not.toContain('>Copy<')
    },
  )

  it('says where a Workflow worktree started, with the short sha and the full one as title', () => {
    const commit = '1a2b3c4d5e6f1a2b3c4d5e6f1a2b3c4d5e6f1a2b'
    const markup = render(workflowDetail({ start: { ref: 'origin/main', commit } }))

    expect(markup).toContain('Workflow worktree from origin/main (1a2b3c4)')
    expect(markup).toContain(`title="${commit}"`)
  })

  it('shows no start line for a Workflow that did not start in a Workflow worktree', () => {
    const markup = render(workflowDetail({ start: null }))

    expect(markup).not.toContain('Workflow worktree from')
  })

  it("links the template's page and the project page", () => {
    const markup = render(workflowDetail({ project_id: 7, template_name: 'feature' }))

    expect(markup).toContain('href="/projects/7/templates/feature"')
    expect(markup).toContain('href="/projects/7"')
    expect(markup).toContain('my-app')
  })

  it('shows the end date once the Workflow ended', () => {
    const markup = render(
      workflowDetail({ status: 'done', ended_at: '2026-01-01T11:30:00Z' }),
    )

    expect(markup).toContain(new Date('2026-01-01T11:30:00Z').toLocaleString())
  })

  it('says who stopped a stopped Workflow', () => {
    const byUser = render(workflowDetail({ status: 'stopped', stop_reason: 'user' }))
    const byServe = render(workflowDetail({ status: 'stopped', stop_reason: 'serve' }))

    expect(byUser).toContain('>stopped<')
    expect(byUser).toContain('stop requested by you')
    expect(byServe).toContain('serve was stopped')
    expect(byServe).not.toContain('stop requested by you')
  })

  it('gives no stop reason to a Workflow that was not stopped', () => {
    const markup = render(workflowDetail({ status: 'failed', stop_reason: null }))

    expect(markup).not.toContain('stop requested by')
    expect(markup).not.toContain('serve was stopped')
  })

  it.each(['running', 'waiting'] as const)('offers Stop on a %s Workflow', (status) => {
    const markup = render(workflowDetail({ status }))

    expect(markup).toContain('>Stop<')
  })

  it.each(['done', 'failed', 'stopped'] as const)('offers no Stop on a %s Workflow', (status) => {
    const markup = render(workflowDetail({ status }))

    expect(markup).not.toContain('>Stop<')
  })

  it('disables Stop while the request is on its way', () => {
    const idle = render(workflowDetail({ status: 'running' }))
    const pending = render(workflowDetail({ status: 'running' }), { pending: true })

    expect(idle).not.toContain('disabled=""')
    expect(pending).toContain('disabled=""')
  })

  it("shows the server's message when the stop was refused", () => {
    const markup = render(workflowDetail({ status: 'running' }), {
      error: 'the workflow is not running',
    })

    expect(markup).toContain('role="alert"')
    expect(markup).toContain('the workflow is not running')
  })

  it('offers Resume in place of Stop on a stopped Workflow only', () => {
    const stopped = render(workflowDetail({ status: 'stopped', stop_reason: 'user' }))
    expect(stopped).toContain('>Resume<')
    expect(stopped).not.toContain('>Stop<')

    for (const status of ['running', 'waiting', 'done', 'failed'] as const) {
      expect(render(workflowDetail({ status })), status).not.toContain('>Resume<')
    }
  })

  it('disables Resume while the request is on its way', () => {
    const stopped = workflowDetail({ status: 'stopped' })

    expect(render(stopped)).not.toContain('disabled=""')
    expect(render(stopped, {}, { pending: true })).toMatch(
      /<button[^>]*disabled=""[^>]*>Resume<\/button>/,
    )
  })

  it("shows the server's message when the resume was refused, next to Resume", () => {
    const markup = render(
      workflowDetail({ status: 'stopped' }),
      {},
      { error: 'the stop is still ending its processes' },
    )

    expect(markup).toContain('role="alert"')
    expect(markup).toContain('the stop is still ending its processes')
    expect(markup.indexOf('>Resume<')).toBeLessThan(markup.indexOf('the stop is still ending'))
  })

  it("does not show a resume refusal on a Workflow that is not stopped, nor a stop refusal on a stopped one", () => {
    const running = render(workflowDetail({ status: 'running' }), {}, { error: 'not stopped' })
    expect(running).not.toContain('not stopped')

    const stopped = render(workflowDetail({ status: 'stopped' }), { error: 'already over' })
    expect(stopped).not.toContain('already over')
  })

  it.each(['running', 'waiting', 'stopped', 'failed'] as const)(
    'offers Cancel workflow on a %s Workflow',
    (status) => {
      expect(render(workflowDetail({ status }))).toContain('>Cancel workflow<')
    },
  )

  it('offers Cancel workflow next to Stop or Resume, and alone on a failed Workflow', () => {
    const running = render(workflowDetail({ status: 'running' }))
    expect(running.indexOf('>Stop<')).toBeLessThan(running.indexOf('>Cancel workflow<'))
    const stopped = render(workflowDetail({ status: 'stopped' }))
    expect(stopped.indexOf('>Resume<')).toBeLessThan(stopped.indexOf('>Cancel workflow<'))
    const failed = render(workflowDetail({ status: 'failed' }))
    expect(failed).not.toContain('>Stop<')
    expect(failed).not.toContain('>Resume<')
  })

  it('offers no Cancel workflow on a done Workflow', () => {
    expect(render(workflowDetail({ status: 'done' }))).not.toContain('>Cancel workflow<')
  })

  it('opens no confirmation until the button is clicked', () => {
    expect(render(workflowDetail({ status: 'running' }))).not.toContain('role="dialog"')
  })

  it('shows when a cancelled Workflow was cancelled, with its earlier stop reason and no button', () => {
    const markup = render(
      workflowDetail({
        status: 'cancelled',
        stop_reason: 'user',
        ended_at: '2026-01-01T11:30:00Z',
        cancelled_at: '2026-01-02T09:15:00Z',
      }),
    )

    expect(markup).toContain('>cancelled<')
    expect(markup).toContain(`cancelled ${new Date('2026-01-02T09:15:00Z').toLocaleString()}`)
    expect(markup).toContain('stop requested by you')
    expect(markup).not.toContain('>Stop<')
    expect(markup).not.toContain('>Resume<')
    expect(markup).not.toContain('>Cancel workflow<')
  })

  it('shows no cancellation date on a Workflow that was not cancelled', () => {
    expect(render(workflowDetail({ status: 'failed' }))).not.toMatch(/cancelled \d/)
  })

  it('names the units a cancelled Workflow had failed in, items of a repeated step by their item', () => {
    const markup = render(
      workflowDetail({
        status: 'cancelled',
        cancelled_at: '2026-01-02T09:15:00Z',
        steps: [
          workflowStepRow({ step: { id: 'spec' }, status: 'done' }),
          workflowStepRow({ step: { id: 'review' }, status: 'failed', failure: 'exit code 3' }),
          workflowStepRow({
            step: { id: 'implement' },
            status: 'failed',
            items: [
              workflowItemRow({ id: 't1', status: 'done' }),
              workflowItemRow({ id: 't2', status: 'failed' }),
            ],
          }),
        ],
      }),
    )

    expect(markup).toContain('failed before: review, implement · t2')
  })

  it('says no earlier failure for a cancelled Workflow that had none, nor for one that is only failed', () => {
    const failedStep = workflowStepRow({ status: 'failed' })
    expect(
      render(workflowDetail({ status: 'cancelled', cancelled_at: '2026-01-02T09:15:00Z' })),
    ).not.toContain('failed before')
    expect(render(workflowDetail({ status: 'failed', steps: [failedStep] }))).not.toContain(
      'failed before',
    )
  })

  it("shows the Workflow's Step cost, Rework cost, Elapsed, Active and Waiting time", () => {
    const markup = render(
      workflowDetail({
        stats: workflowStats({
          cost: { kind: 'recorded', usd: 1.5, unknown_calls: 0 },
          rework_cost: { kind: 'recorded', usd: 0.25, unknown_calls: 0 },
          elapsed_ms: 7_200_000,
          active_ms: 1_800_000,
          waiting: {
            gate_ms: 1_200_000,
            user_ms: 0,
            queue_ms: 0,
            stopped_ms: 0,
            other_ms: 4_200_000,
            not_recorded_ms: 0,
          },
        }),
      }),
    )

    expect(fieldValue(markup, 'Step cost')).toBe('$1.5000')
    expect(fieldValue(markup, 'Rework cost')).toBe('$0.2500')
    expect(fieldValue(markup, 'Elapsed time')).toBe('2h00m')
    expect(fieldValue(markup, 'Active time')).toBe('30m00s')
    expect(fieldValue(markup, 'Waiting time')).toBe('1h30m')
    // Only the causes that have some time.
    expect(fieldValue(markup, 'Gate')).toBe('20m00s')
    expect(fieldValue(markup, 'Other')).toBe('1h10m')
    expect(markup).not.toContain('>Queue<')
  })

  it('marks a cost with unknown calls `+?` and says "not recorded" for figures the Archive lacks', () => {
    const markup = render(
      workflowDetail({
        stats: workflowStats({
          cost: { kind: 'estimated', usd: 1.5, unknown_calls: 2 },
          rework_cost: null,
          waiting: {
            gate_ms: 0,
            user_ms: 0,
            queue_ms: 0,
            stopped_ms: 0,
            other_ms: 0,
            not_recorded_ms: 5_400_000,
          },
        }),
      }),
    )

    expect(markup).toContain('~$1.5000 +?')
    expect(fieldValue(markup, 'Rework cost')).toBe('not recorded')
    expect(fieldValue(markup, 'Waiting time')).toBe('1h30m')
    expect(fieldValue(markup, 'Not recorded')).toBe('1h30m')
  })
})
