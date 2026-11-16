import { describe, expect, it } from 'vitest'
import { localInstant, projectRow, triggerRow } from '../test-data'
import {
  awaitingFirstReads,
  failedReads,
  readFailed,
  triggerProjects,
  upcomingTriggers,
} from './upcomingTriggers'

describe('triggerProjects', () => {
  it('keeps the projects that are shown, with their name', () => {
    const projects = triggerProjects([
      projectRow({ id: 1, root: '/code/my-app' }),
      projectRow({ id: 2, root: '/code/other' }),
    ])

    expect(projects).toEqual([
      { id: 1, name: 'my-app' },
      { id: 2, name: 'other' },
    ])
  })

  it('skips the hidden projects and the none project', () => {
    const projects = triggerProjects([
      projectRow({ id: 1, root: '/code/shown' }),
      projectRow({ id: 2, root: '/code/hidden', hidden: true }),
      projectRow({ id: null, root: null }),
    ])

    expect(projects).toEqual([{ id: 1, name: 'shown' }])
  })
})

describe('upcomingTriggers', () => {
  const app = { id: 1, name: 'my-app' }
  const api = { id: 2, name: 'api' }

  it('keeps the armed triggers that have a Next due time, with their project', () => {
    const rows = upcomingTriggers([
      {
        project: app,
        triggers: [
          triggerRow({ name: 'nightly', state: 'armed', next_due: { at: localInstant(5, 9, 0) } }),
        ],
      },
    ])

    expect(rows).toHaveLength(1)
    expect(rows[0].project).toEqual(app)
    expect(rows[0].trigger.name).toBe('nightly')
  })

  it('drops the triggers without a Next due time and the ones that are not armed', () => {
    const due = { at: localInstant(5, 9, 0) }
    const rows = upcomingTriggers([
      {
        project: app,
        triggers: [
          triggerRow({ name: 'chain', kind: 'workflow_end', state: 'armed', next_due: null }),
          triggerRow({ name: 'invalid', state: 'invalid', next_due: null }),
          triggerRow({ name: 'free', state: 'unarmed', next_due: due }),
          triggerRow({ name: 'review', state: 'needs_review', next_due: due }),
          triggerRow({ name: 'gone', state: 'removed', next_due: due }),
          triggerRow({ name: 'by-hand', kind: 'command', state: 'armed', manual_only: true }),
          triggerRow({ name: 'kept', state: 'armed', next_due: due }),
        ],
      },
    ])

    expect(rows.map((row) => row.trigger.name)).toEqual(['kept'])
  })

  it('orders at once, then after the current check, then by ascending time, across projects', () => {
    const rows = upcomingTriggers([
      {
        project: app,
        triggers: [
          triggerRow({ name: 'late', state: 'armed', next_due: { at: localInstant(6, 8, 0) } }),
          triggerRow({ name: 'after', state: 'armed', next_due: 'after_current_check' }),
        ],
      },
      {
        project: api,
        triggers: [
          triggerRow({ name: 'soon', state: 'armed', next_due: { at: localInstant(5, 9, 0) } }),
          triggerRow({ name: 'now', state: 'armed', next_due: 'at_once' }),
        ],
      },
    ])

    expect(rows.map((row) => row.trigger.name)).toEqual(['now', 'after', 'soon', 'late'])
  })

  it('keeps the given order between two triggers due at the same time', () => {
    const at = { at: localInstant(5, 9, 0) }
    const rows = upcomingTriggers([
      { project: app, triggers: [triggerRow({ name: 'b', state: 'armed', next_due: at })] },
      { project: api, triggers: [triggerRow({ name: 'a', state: 'armed', next_due: at })] },
    ])

    expect(rows.map((row) => row.trigger.name)).toEqual(['b', 'a'])
  })

  it('is empty when there is no trigger', () => {
    expect(upcomingTriggers([])).toEqual([])
  })
})

describe('awaitingFirstReads', () => {
  const read = { data: undefined, failureCount: 0, errorUpdateCount: 0 }

  it('waits while a project is on its first attempt', () => {
    expect(awaitingFirstReads([{ ...read, data: [] }, read])).toBe(true)
  })

  it('stops waiting once every project was read or has failed once', () => {
    expect(
      awaitingFirstReads([
        { ...read, data: [] },
        { ...read, failureCount: 1 },
        { ...read, errorUpdateCount: 1 },
      ]),
    ).toBe(false)
    expect(awaitingFirstReads([])).toBe(false)
  })
})

describe('failedReads', () => {
  const read = { data: undefined, failureCount: 0, errorUpdateCount: 0 }

  it('counts the projects without Triggers whose read failed, even while it retries', () => {
    expect(
      failedReads([
        { ...read, failureCount: 1 },
        { ...read, errorUpdateCount: 1 },
        read,
      ]),
    ).toBe(2)
  })

  it('does not count a project whose earlier Triggers are still there', () => {
    expect(failedReads([{ data: [], failureCount: 2, errorUpdateCount: 1 }])).toBe(0)
  })
})

describe('readFailed', () => {
  it('tells a read with nothing to show that failed from one still on its first attempt', () => {
    expect(readFailed({ data: undefined, failureCount: 1, errorUpdateCount: 0 })).toBe(true)
    expect(readFailed({ data: undefined, failureCount: 0, errorUpdateCount: 0 })).toBe(false)
    expect(readFailed({ data: { paused: false }, failureCount: 1, errorUpdateCount: 1 })).toBe(false)
  })
})
