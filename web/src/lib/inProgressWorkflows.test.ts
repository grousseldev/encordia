import { describe, expect, it } from 'vitest'
import { workflowRow } from '../test-data'
import { inProgressWorkflows } from './inProgressWorkflows'

describe('inProgressWorkflows', () => {
  it('keeps the running, waiting and stopped Workflows of the template, in the order given', () => {
    const rows = [
      workflowRow({ id: 5, template_name: 'feature', status: 'stopped' }),
      workflowRow({ id: 4, template_name: 'feature', status: 'running' }),
      workflowRow({ id: 3, template_name: 'feature', status: 'waiting' }),
    ]

    expect(inProgressWorkflows(rows, 'feature').map((w) => w.id)).toEqual([5, 4, 3])
  })

  it('leaves out failed and done Workflows', () => {
    const rows = [
      workflowRow({ id: 1, template_name: 'feature', status: 'failed' }),
      workflowRow({ id: 2, template_name: 'feature', status: 'done' }),
    ]

    expect(inProgressWorkflows(rows, 'feature')).toEqual([])
  })

  it('leaves out cancelled Workflows, even one that was stopped or running when cancelled', () => {
    const rows = [
      workflowRow({ id: 1, template_name: 'feature', status: 'cancelled' }),
      workflowRow({ id: 2, template_name: 'feature', status: 'running' }),
    ]

    expect(inProgressWorkflows(rows, 'feature').map((w) => w.id)).toEqual([2])
  })

  it('leaves out the Workflows of another template, one that only shares a prefix included', () => {
    const rows = [
      workflowRow({ id: 1, template_name: 'feature-impl', status: 'running' }),
      workflowRow({ id: 2, template_name: 'Feature', status: 'running' }),
      workflowRow({ id: 3, template_name: 'feature', status: 'running' }),
    ]

    expect(inProgressWorkflows(rows, 'feature').map((w) => w.id)).toEqual([3])
  })

  it('is empty while the Workflows are not loaded', () => {
    expect(inProgressWorkflows(null, 'feature')).toEqual([])
  })
})
