// The "Check now" button of a trigger (spec #449), shared by its row
// (`ProjectTriggers`) and its page (`TriggerView`): it asks for a Manual
// check, greyed with the reason when the check cannot start (`lib/triggerState`).
// A refusal shows inline; once the request is accepted the result comes
// through `trigger-change`, which refreshes the page around it.

import { useState } from 'react'
import type { TriggerRow } from '../bindings/TriggerRow'
import { checkTrigger } from '../lib/api'
import { manualCheckButton } from '../lib/triggerState'

export function CheckNowButton({
  projectId,
  trigger,
}: {
  projectId: number
  trigger: Pick<TriggerRow, 'name' | 'kind' | 'manual_check'>
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const button = manualCheckButton(trigger.kind, trigger.manual_check)
  if (button === null) return null

  const click = async () => {
    setBusy(true)
    setError(null)
    try {
      const result = await checkTrigger({ projectId, name: trigger.name })
      if (!result.ok) setError(result.message)
    } catch {
      setError('Could not ask for the check. Try again.')
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <button
        type="button"
        disabled={!button.available || busy}
        title={button.title}
        aria-label={button.title}
        onClick={() => void click()}
        className="rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50 disabled:opacity-50"
      >
        {button.label}
      </button>
      {error !== null && (
        <p role="alert" className="w-full text-sm text-red-600">
          {error}
        </p>
      )}
    </>
  )
}
