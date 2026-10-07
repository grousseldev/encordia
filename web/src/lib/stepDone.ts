// "Step done" on a step's Terminal page: ends the step, then takes the user
// to the Workflow page, the step (and its item, for a repeated step)
// selected, where the deliverable shows. A
// refusal (409: the step is not waiting for the user, the session has no
// marked deliverable yet…) keeps the user on the Terminal page with the server's message.

import { markStepDone, type StepDoneResult, type StepRef } from './api'
import { workflowStepPath } from './format'

export async function completeStep(
  step: StepRef,
  navigate: (path: string) => void,
  itemId: string | null = null,
): Promise<StepDoneResult> {
  const result = await markStepDone(step)
  if (result.ok) navigate(workflowStepPath(step.workflowId, step.stepId, itemId))
  return result
}
