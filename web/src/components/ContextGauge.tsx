// An agent's Context size against its model's Context window, as a thin bar
// and `<pct>% <size>/<window>` (milestone 6 bis, spec #206, ADR 0016). The
// percentage, the fill and the color come from `contextGauge`; without a
// window only the raw size is shown. `MainContextGauge` shows the main
// agent's, in the Workflow step panel's Overview tab (spec #283) and under the
// Terminal's Usage fields.

import type { ContextSize } from '../bindings/ContextSize'
import { contextGauge } from '../lib/contextGauge'
import { GAUGE_BAR_CLASS, GAUGE_TEXT_CLASS } from '../lib/gaugeColors'
import { formatTokens } from '../lib/format'
import { mainAgent } from '../lib/mainAgent'
import { useSessionDetail } from '../lib/useSessionDetail'

export interface MainContextGaugeProps {
  source: string
  /** `null` until the Source's state file or the Workflow names a session. */
  sessionId: string | null
}

/** The Context window gauge of a session's main agent, in its own `<dl>`,
 * read from the session detail query (so `live.ts` keeps it current). Nothing
 * while the detail loads or fails (even with older data cached), when the
 * session is not in the Archive yet or when the main agent has no Context
 * size. */
export function MainContextGauge({ source, sessionId }: MainContextGaugeProps) {
  const detail = useSessionDetail(source, sessionId ?? undefined)
  if (sessionId === null || detail.status !== 'success' || !detail.data.found) return null
  const main = mainAgent(detail.data.detail.session)
  if (main?.context == null) return null
  return (
    <dl>
      <ContextGauge
        context={main.context}
        contextWindow={detail.data.detail.agent_context_windows[main.id]}
      />
    </dl>
  )
}

export interface ContextGaugeProps {
  context: ContextSize
  /** The Context window of the model of the agent's last call, when the
   * Price table knows it (`SessionDetail.agent_context_windows`). */
  contextWindow: number | undefined
}

/** One `<dl>` group (a `dt`, then one `dd` for the text and one for the
 * bar), to be placed inside the caller's `<dl>`. */
export function ContextGauge({ context, contextWindow }: ContextGaugeProps) {
  const gauge = contextGauge(context.tokens, contextWindow)
  return (
    <div className="flex flex-wrap items-baseline justify-between gap-x-2 border-b border-border py-1">
      <dt className="text-muted">Context window</dt>
      {gauge === null || contextWindow === undefined ? (
        <dd>{formatTokens(context.tokens)}</dd>
      ) : (
        <dd>
          <span className={`font-display ${GAUGE_TEXT_CLASS[gauge.level]}`}>{gauge.percent}%</span>{' '}
          {formatTokens(context.tokens)}/{formatTokens(contextWindow)}
        </dd>
      )}
      {gauge !== null && (
        <dd className="mt-1 h-1 basis-full overflow-hidden rounded bg-surface-2">
          <div
            className={`h-full ${GAUGE_BAR_CLASS[gauge.level]}`}
            style={{ width: `${gauge.fill}%` }}
          />
        </dd>
      )}
    </div>
  )
}
