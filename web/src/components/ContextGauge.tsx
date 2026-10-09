// An agent's Context size against its model's Context window, as a thin bar
// and `<pct>% <size>/<window>` (milestone 6 bis, spec #206, ADR 0016). The
// percentage, the fill and the color come from `contextGauge`; without a
// window only the raw size is shown.

import type { ContextSize } from '../bindings/ContextSize'
import { type ContextLevel, contextGauge } from '../lib/contextGauge'
import { formatTokens } from '../lib/format'

const BAR: Record<ContextLevel, string> = {
  success: 'bg-green-600',
  warning: 'bg-amber-500',
  error: 'bg-red-600',
}

const TEXT: Record<ContextLevel, string> = {
  success: 'text-green-700',
  warning: 'text-amber-600',
  error: 'text-red-700',
}

export interface ContextGaugeProps {
  context: ContextSize
  /** The Context window of the model of the agent's last call, when the
   * Price table knows it (`SessionDetail.agent_context_windows`). */
  contextWindow: number | undefined
}

export function ContextGauge({ context, contextWindow }: ContextGaugeProps) {
  const gauge = contextGauge(context.tokens, contextWindow)
  return (
    <div className="border-b border-neutral-100 py-1">
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-neutral-500">Context window</span>
        {gauge === null || contextWindow === undefined ? (
          <span>{formatTokens(context.tokens)}</span>
        ) : (
          <span>
            <span className={TEXT[gauge.level]}>{gauge.percent}%</span>{' '}
            {formatTokens(context.tokens)}/{formatTokens(contextWindow)}
          </span>
        )}
      </div>
      {gauge !== null && (
        <div className="mt-1 h-1 overflow-hidden rounded bg-neutral-200">
          <div
            className={`h-full ${BAR[gauge.level]}`}
            style={{ width: `${gauge.fill}%` }}
          />
        </div>
      )}
    </div>
  )
}
