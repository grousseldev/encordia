import { describe, expect, it } from 'vitest'
import { triggerRow } from '../test-data'
import { triggersNeedingReview } from './triggersNeedingReview'

describe('triggersNeedingReview', () => {
  const app = { id: 1, name: 'my-app' }
  const api = { id: 2, name: 'api' }

  it('keeps only the needs_review triggers, with their project', () => {
    const rows = triggersNeedingReview([
      {
        project: app,
        triggers: [
          triggerRow({ name: 'armed', state: 'armed' }),
          triggerRow({ name: 'invalid', state: 'invalid' }),
          triggerRow({ name: 'free', state: 'unarmed' }),
          triggerRow({ name: 'review', state: 'needs_review' }),
          triggerRow({ name: 'gone', state: 'removed' }),
        ],
      },
    ])

    expect(rows).toHaveLength(1)
    expect(rows[0].project).toEqual(app)
    expect(rows[0].trigger.name).toBe('review')
  })

  it('orders by project name, then Trigger name', () => {
    const rows = triggersNeedingReview([
      {
        project: app,
        triggers: [
          triggerRow({ name: 'b', state: 'needs_review' }),
          triggerRow({ name: 'a', state: 'needs_review' }),
        ],
      },
      { project: api, triggers: [triggerRow({ name: 'z', state: 'needs_review' })] },
    ])

    expect(rows.map((row) => `${row.project.name}/${row.trigger.name}`)).toEqual([
      'api/z',
      'my-app/a',
      'my-app/b',
    ])
  })

  it('is empty when there is no trigger', () => {
    expect(triggersNeedingReview([])).toEqual([])
  })
})
