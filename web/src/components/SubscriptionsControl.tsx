// The navigation bar's "Subscriptions" button and the modal it opens
// (milestone 4c, spec #353). The caller owns whether it is open, so closing
// the modal leaves the page, and everything it had, as it was.

import { SubscriptionsDialog } from './SubscriptionsDialog'

export interface SubscriptionsControlProps {
  open: boolean
  onOpen: () => void
  onClose: () => void
}

export function SubscriptionsControl({ open, onOpen, onClose }: SubscriptionsControlProps) {
  return (
    <>
      <button
        type="button"
        aria-haspopup="dialog"
        onClick={onOpen}
        className="ml-auto text-sm text-neutral-600 hover:underline"
      >
        Subscriptions
      </button>
      {open && <SubscriptionsDialog onClose={onClose} />}
    </>
  )
}
