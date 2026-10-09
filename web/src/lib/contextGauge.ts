// What the "Context window" gauge shows for an agent's Context size against
// its model's Context window (milestone 6 bis, spec #206, ADR 0016).

export type ContextLevel = 'success' | 'warning' | 'error'

export interface ContextGaugeReading {
  /** The ratio as a whole percentage, never capped: `104` above the window. */
  percent: number
  /** The bar's filled width, 0 to 100: the exact ratio, capped. */
  fill: number
  /** The third the exact (unrounded) ratio is in: below 1/3, below 2/3, or
   * from 2/3 up, above the window included. */
  level: ContextLevel
}

/** The gauge of a Context size against a Context window; `null` when the
 * window is unknown (the gauge then shows the raw size only, no bar, no
 * percentage, no color). The level compares integers, so that exactly a
 * third or two thirds never lands in the lower third by rounding. */
export function contextGauge(
  tokens: number,
  window: number | undefined,
): ContextGaugeReading | null {
  if (window === undefined || window <= 0) return null
  const ratio = tokens / window
  const level: ContextLevel =
    tokens * 3 < window ? 'success' : tokens * 3 < window * 2 ? 'warning' : 'error'
  return { percent: Math.round(ratio * 100), fill: Math.min(ratio * 100, 100), level }
}
