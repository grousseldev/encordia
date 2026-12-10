import { describe, expect, it } from 'vitest'
import { inProgressWorkflowRow } from '../test-data'
import { statusSummary, workflowActivity } from './homeWorkflows'

describe('workflowActivity', () => {
  it('says which Gate a waiting Workflow waits for, on which step, and for which Item', () => {
    const row = inProgressWorkflowRow({
      status: 'waiting',
      waiting: [
        { step_id: 'spec', item_id: null, waiting_for: 'gate' },
        { step_id: 'build', item_id: 't2', waiting_for: 'gate' },
      ],
    })

    expect(workflowActivity(row)).toBe(
      'Waiting for the Gate of step spec; waiting for the Gate of step build, item t2',
    )
  })

  it('says a waiting Workflow waits for you, in the Terminal of the step', () => {
    const row = inProgressWorkflowRow({
      status: 'waiting',
      waiting: [{ step_id: 'talk', item_id: null, waiting_for: 'user' }],
    })

    expect(workflowActivity(row)).toBe('Waiting for you in the Terminal of step talk')
  })

  it('says a Workflow runs the step whose agent works in its Step terminal', () => {
    const row = inProgressWorkflowRow({
      status: 'running',
      running: [{ step_id: 'talk', item_id: null }],
      waiting: [],
    })

    expect(workflowActivity(row)).toBe('Running step talk')
  })

  it('says a Workflow waits for you as soon as one agent in a Step terminal handed back', () => {
    const row = inProgressWorkflowRow({
      status: 'waiting',
      running: [{ step_id: 'build', item_id: 't1' }],
      waiting: [{ step_id: 'build', item_id: 't2', waiting_for: 'user' }],
    })

    expect(workflowActivity(row)).toBe('Waiting for you in the Terminal of step build, item t2')
  })

  it('lists the running steps, with their Item', () => {
    const row = inProgressWorkflowRow({
      status: 'running',
      running: [
        { step_id: 'plan', item_id: null },
        { step_id: 'build', item_id: 't1' },
      ],
    })

    expect(workflowActivity(row)).toBe('Running step plan; running step build, item t1')
  })

  it('says a running Workflow with no step running is starting its next step', () => {
    expect(workflowActivity(inProgressWorkflowRow({ status: 'running' }))).toBe(
      'Starting the next step',
    )
  })

  it('says by whom and when a stopped Workflow was stopped', () => {
    const at = '2026-09-20T09:00:00Z'
    const when = new Date(at).toLocaleString()

    expect(
      workflowActivity(
        inProgressWorkflowRow({ status: 'stopped', stopped: { reason: 'user', at } }),
      ),
    ).toBe(`Stopped by you on ${when}`)
    expect(
      workflowActivity(
        inProgressWorkflowRow({ status: 'stopped', stopped: { reason: 'serve', at } }),
      ),
    ).toBe(`Stopped when serve stopped, on ${when}`)
  })
})

describe('statusSummary', () => {
  it('counts the statuses present, running then waiting then stopped', () => {
    const rows = [
      inProgressWorkflowRow({ status: 'stopped' }),
      inProgressWorkflowRow({ status: 'waiting' }),
      inProgressWorkflowRow({ status: 'running' }),
      inProgressWorkflowRow({ status: 'waiting' }),
    ]

    expect(statusSummary(rows)).toEqual([
      { status: 'running', count: 1 },
      { status: 'waiting', count: 2 },
      { status: 'stopped', count: 1 },
    ])
  })

  it('leaves out the absent statuses and puts any other status last, in first-appearance order', () => {
    const rows = [
      { status: 'failed' as const },
      { status: 'done' as const },
      { status: 'stopped' as const },
      { status: 'failed' as const },
    ]

    expect(statusSummary(rows)).toEqual([
      { status: 'stopped', count: 1 },
      { status: 'failed', count: 2 },
      { status: 'done', count: 1 },
    ])
  })

  it('is empty for no Workflow', () => {
    expect(statusSummary([])).toEqual([])
  })
})
