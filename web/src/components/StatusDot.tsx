import { statusTone, type Status, type Tone } from '../lib/statusTone'

const DOT_COLORS: Record<Tone, string> = {
  info: 'bg-info',
  success: 'bg-success',
  warning: 'bg-warning',
  error: 'bg-error',
  muted: 'bg-muted',
  pale: 'bg-pale',
}

/** A small round dot in a status's colour; its `title` and `aria-label` tell
 * the status. */
export function StatusDot({ status }: { status: Status }) {
  return (
    <span
      role="img"
      title={status}
      aria-label={status}
      className={`inline-block h-2.5 w-2.5 shrink-0 rounded-full ${DOT_COLORS[statusTone(status).tone]}`}
    />
  )
}
