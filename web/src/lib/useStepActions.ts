// The requests behind the step panel's Terminal actions (spec #109): "Step
// done", "Reopen terminal", "Take over" and "Retry". Each names its step and,
// for an item of a repeated step, the item (spec #138): the request goes to
// the item route. Reopen and Take over take the user to the Terminal page;
// Step done and Retry keep them on the step. The Workflow is refetched whatever the server said: a `409` means the step moved on,
// and the detail shows where. A refusal's message is kept until `reset`.

import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useNavigate } from 'react-router'
import { reopenStepTerminal, retryStep, takeOverStep, workflowKeys } from './api'
import { terminalPath } from './format'
import { completeStep } from './stepDone'

export interface StepActionRequests {
  pending: boolean
  /** The server's message for the last request it refused, or a generic one
   * when the request itself failed. */
  error: string | null
  done: (stepId: string, itemId: string | null) => void
  reopen: (stepId: string, itemId: string | null) => void
  takeOver: (stepId: string, itemId: string | null) => void
  retry: (stepId: string, itemId: string | null) => void
  /** Forgets the last error (another step opens). */
  reset: () => void
}

type Action = 'done' | 'reopen' | 'takeOver' | 'retry'

export function useStepActions(workflowId: number): StepActionRequests {
  const queryClient = useQueryClient()
  const navigate = useNavigate()

  // One mutation for the four actions: a step offers one request at a time,
  // and the last one's outcome is the only message worth showing.
  const request = useMutation({
    mutationFn: async ({
      action,
      stepId,
      itemId,
    }: {
      action: Action
      stepId: string
      itemId: string | null
    }) => {
      const step = { workflowId, stepId, itemId }
      if (action === 'done') return completeStep(step, (path) => navigate(path))
      if (action === 'retry') return retryStep(step)
      const result = await (action === 'reopen' ? reopenStepTerminal(step) : takeOverStep(step))
      if (result.ok) navigate(terminalPath(result.terminalId))
      return result
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: workflowKeys.detail(workflowId) }),
  })

  let error: string | null = null
  if (request.data?.ok === false) error = request.data.message
  else if (request.isError) error = 'The request failed. Try again.'

  return {
    pending: request.isPending,
    error,
    done: (stepId, itemId) => request.mutate({ action: 'done', stepId, itemId }),
    reopen: (stepId, itemId) => request.mutate({ action: 'reopen', stepId, itemId }),
    takeOver: (stepId, itemId) => request.mutate({ action: 'takeOver', stepId, itemId }),
    retry: (stepId, itemId) => request.mutate({ action: 'retry', stepId, itemId }),
    reset: request.reset,
  }
}
