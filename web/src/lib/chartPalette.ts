// What the Recharts charts share (ADR 0050): the series colors, retuned for
// the dark theme, and the chart chrome. With the stylesheet, this is the only
// place that holds literal colors; a status colour never comes from here
// (`statusTone` gives it, as a CSS variable).

/** The bars' colors, in series order. */
export const PALETTE = [
  '#60a5fa',
  '#fbbf24',
  '#4ade80',
  '#c084fc',
  '#f87171',
  '#22d3ee',
  '#facc15',
  '#f472b6',
  '#94a3b8',
]

/** The two series of a stack that has no more than two (Active and Waiting). */
export const PAIR_COLORS = ['#60a5fa', '#64748b']

/** Grid, axes, tooltip and reference lines, matching the tokens of
 * `index.css` (`border`, `muted`, `surface-2`, `text`, `subtle`). */
export const CHART_CHROME = {
  grid: '#334155',
  axis: '#94a3b8',
  changeLine: '#94a3b8',
  rowLine: '#64748b',
  tooltip: {
    background: '#1e293b',
    border: '1px solid #334155',
    color: '#f8fafc',
  },
}

/** The props that give an axis the dark chrome. */
export const AXIS_PROPS = {
  fontSize: 12,
  tick: { fill: CHART_CHROME.axis },
  stroke: CHART_CHROME.grid,
}
