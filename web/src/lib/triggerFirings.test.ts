import { describe, expect, it } from 'vitest'
import { firing, triggerDetail, workflowTriggerLink } from '../test-data'
import { endedWorkflowId } from './triggerFirings'

describe('endedWorkflowId', () => {
  const link = workflowTriggerLink({ key: '5', subject: '5', firing_id: 9 })

  it("is the ended Workflow of the Firing that launched the Workflow, for a Workflow-end trigger", () => {
    const detail = triggerDetail({
      firings: [
        firing({ id: 10, subject: '6', values: { 'workflow-id': '6' } }),
        firing({ id: 9, subject: '5', values: { 'workflow-id': '5' } }),
      ],
    })

    expect(endedWorkflowId(link, detail)).toBe(5)
  })

  it('is null while the trigger is not read yet', () => {
    expect(endedWorkflowId(link, null)).toBeNull()
  })

  it('is null for a Subject that is not an ended Workflow', () => {
    const detail = triggerDetail({
      firings: [firing({ id: 9, subject: 'pr-5', values: { pr: '5' } })],
    })

    expect(endedWorkflowId(workflowTriggerLink({ subject: 'pr-5', firing_id: 9 }), detail)).toBeNull()
  })

  it('is null for a launch without a Subject or whose Firing is not listed', () => {
    const detail = triggerDetail({ firings: [firing({ id: 3 })] })

    expect(endedWorkflowId(workflowTriggerLink({ subject: null, firing_id: 3 }), detail)).toBeNull()
    expect(endedWorkflowId(link, detail)).toBeNull()
  })
})
