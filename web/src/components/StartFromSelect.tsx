// The Run box's "Start from" select (milestone 6j, ADR 0032): the Start
// points a new Workflow worktree can start from, in the order the server
// gives them (the Default branch first). A start point that is not clean
// stays in the list, disabled and labelled with its reason, so the user knows
// what to do to make it one.

import type { StartPoint } from '../bindings/StartPoint'

export interface StartFromSelectProps {
  startPoints: StartPoint[]
  /** The `ref` selected. */
  value: string
  onChange: (ref: string) => void
  className: string
}

export function StartFromSelect({ startPoints, value, onChange, className }: StartFromSelectProps) {
  return (
    <label className="flex flex-col gap-1 text-sm">
      Start from
      <select
        value={value}
        onChange={(event) => onChange(event.target.value)}
        aria-label="Start from"
        className={className}
      >
        {startPoints.map((point) => (
          <option key={point.ref} value={point.ref} disabled={!point.clean}>
            {point.clean
              ? `${point.ref} (${point.commit.slice(0, 7)})`
              : `${point.ref} (${point.reason ?? 'not clean'})`}
          </option>
        ))}
      </select>
    </label>
  )
}
