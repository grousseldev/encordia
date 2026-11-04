// A confirmation over the page, built on `Dialog`: a title, a message and two
// buttons. The labels have no default (a bare "Cancel" would be ambiguous
// next to an action that cancels something): the caller names each. The
// dismiss button is the safe one and gets the initial focus. While `pending`
// both buttons are disabled, the confirm one shows `pendingLabel`, and
// Escape and a click outside are ignored. A refusal (`error`) shows inside,
// the dialog staying open; the caller closes it once the action succeeded.
// Optional `children` show between the message and the error, and
// `confirmDisabled` disables the confirm button alone.

import type { ReactNode } from 'react'
import { Dialog, DIALOG_SAFE_ATTRIBUTE } from './Dialog'

export interface ConfirmDialogProps {
  title: string
  message: string
  confirmLabel: string
  dismissLabel: string
  /** The confirm button's text while `pending`. */
  pendingLabel: string
  tone: 'default' | 'danger'
  pending: boolean
  /** The server's refusal, if any. */
  error: string | null
  /** Disables the confirm button on top of `pending` (a box not yet checked). */
  confirmDisabled?: boolean
  /** Extra content, shown between the message and the error. */
  children?: ReactNode
  onConfirm: () => void
  onDismiss: () => void
}

const CONFIRM_CLASSES: Record<ConfirmDialogProps['tone'], string> = {
  default: 'bg-neutral-900 hover:bg-neutral-700',
  danger: 'bg-red-600 hover:bg-red-700',
}

export function ConfirmDialog({
  title,
  message,
  confirmLabel,
  dismissLabel,
  pendingLabel,
  tone,
  pending,
  error,
  confirmDisabled = false,
  children,
  onConfirm,
  onDismiss,
}: ConfirmDialogProps) {
  const safe = { [DIALOG_SAFE_ATTRIBUTE]: '' }
  return (
    <Dialog
      title={title}
      onClose={() => {
        if (!pending) onDismiss()
      }}
    >
      <p className="px-4 py-3 text-sm">{message}</p>
      {children}
      {error !== null && (
        <p role="alert" className="px-4 pb-3 text-sm text-red-600">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2 px-4 pb-3 text-sm">
        <button
          type="button"
          {...safe}
          disabled={pending}
          onClick={onDismiss}
          className="rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50 disabled:opacity-50"
        >
          {dismissLabel}
        </button>
        <button
          type="button"
          disabled={pending || confirmDisabled}
          onClick={onConfirm}
          className={`rounded px-3 py-1 text-white disabled:opacity-50 ${CONFIRM_CLASSES[tone]}`}
        >
          {pending ? pendingLabel : confirmLabel}
        </button>
      </div>
    </Dialog>
  )
}
