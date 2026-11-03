// The classes of a gauge's colour by level (`contextGauge`'s thirds): the
// Context window gauge's and the Subscription gauges' alike. Each level's
// colour is the CSS variable of the same name (`index.css`), for the bar fill
// and the percentage text alike.

import type { ContextLevel } from './contextGauge'

export const GAUGE_BAR_CLASS: Record<ContextLevel, string> = {
  success: 'bg-(--success)',
  warning: 'bg-(--warning)',
  error: 'bg-(--error)',
}

export const GAUGE_TEXT_CLASS: Record<ContextLevel, string> = {
  success: 'text-(--success)',
  warning: 'text-(--warning)',
  error: 'text-(--error)',
}
