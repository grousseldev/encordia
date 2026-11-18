// What the Recharts charts share (ADR 0050, ADR 0051): the series colors and
// the chart chrome, one set per applied Theme, of the same shape. With the
// stylesheet, this is the only place that holds literal colors; a status
// colour never comes from here (`statusTone` gives it, as a CSS variable).

import type { AppliedTheme } from './themeState'

export interface ChartPalette {
  /** The bars' colors, in series order. */
  palette: string[]
  /** The two series of a stack that has no more than two (Active and Waiting). */
  pairColors: string[]
  /** Grid, axes, tooltip and reference lines, matching the tokens of
   * `index.css` (`border`, `muted`, `surface-2`, `text`, `subtle`). */
  chrome: {
    grid: string
    axis: string
    changeLine: string
    rowLine: string
    tooltip: { background: string; border: string; color: string }
  }
  /** The props that give an axis the Theme's chrome. */
  axisProps: { fontSize: number; tick: { fill: string }; stroke: string }
}

function build(palette: string[], pairColors: string[], chrome: ChartPalette['chrome']): ChartPalette {
  return {
    palette,
    pairColors,
    chrome,
    axisProps: { fontSize: 12, tick: { fill: chrome.axis }, stroke: chrome.grid },
  }
}

const DARK = build(
  ['#60a5fa', '#fbbf24', '#4ade80', '#c084fc', '#f87171', '#22d3ee', '#facc15', '#f472b6', '#94a3b8'],
  ['#60a5fa', '#64748b'],
  {
    grid: '#334155',
    axis: '#94a3b8',
    changeLine: '#94a3b8',
    rowLine: '#64748b',
    tooltip: { background: '#1e293b', border: '1px solid #334155', color: '#f8fafc' },
  },
)

// Each series colour is at least 3:1 on `surface` and `canvas`.
const LIGHT = build(
  ['#2563eb', '#d97706', '#16a34a', '#9333ea', '#dc2626', '#0891b2', '#a16207', '#db2777', '#64748b'],
  ['#2563eb', '#64748b'],
  {
    grid: '#cbd5e1',
    axis: '#475569',
    changeLine: '#475569',
    rowLine: '#94a3b8',
    tooltip: { background: '#f1f5f9', border: '1px solid #cbd5e1', color: '#0f172a' },
  },
)

export function chartPalette(theme: AppliedTheme): ChartPalette {
  return theme === 'light' ? LIGHT : DARK
}
