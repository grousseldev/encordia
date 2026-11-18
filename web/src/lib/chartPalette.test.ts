import { describe, expect, it } from 'vitest'
import { chartPalette } from './chartPalette'

describe('chartPalette', () => {
  it('gives both Themes the same shape', () => {
    const dark = chartPalette('dark')
    const light = chartPalette('light')
    expect(Object.keys(light).sort()).toEqual(Object.keys(dark).sort())
    expect(light.palette).toHaveLength(dark.palette.length)
    expect(light.pairColors).toHaveLength(2)
    expect(dark.pairColors).toHaveLength(2)
    expect(Object.keys(light.chrome).sort()).toEqual(Object.keys(dark.chrome).sort())
    expect(Object.keys(light.chrome.tooltip).sort()).toEqual(Object.keys(dark.chrome.tooltip).sort())
    expect(Object.keys(light.axisProps).sort()).toEqual(Object.keys(dark.axisProps).sort())
  })

  it('keeps the dark values unchanged', () => {
    expect(chartPalette('dark')).toEqual({
      palette: ['#60a5fa', '#fbbf24', '#4ade80', '#c084fc', '#f87171', '#22d3ee', '#facc15', '#f472b6', '#94a3b8'],
      pairColors: ['#60a5fa', '#64748b'],
      chrome: {
        grid: '#334155',
        axis: '#94a3b8',
        changeLine: '#94a3b8',
        rowLine: '#64748b',
        tooltip: { background: '#1e293b', border: '1px solid #334155', color: '#f8fafc' },
      },
      axisProps: { fontSize: 12, tick: { fill: '#94a3b8' }, stroke: '#334155' },
    })
  })

  it('differs in Light', () => {
    const dark = chartPalette('dark')
    const light = chartPalette('light')
    expect(light.palette).not.toEqual(dark.palette)
    expect(light.chrome.grid).not.toEqual(dark.chrome.grid)
    expect(light.chrome.tooltip.background).toBe('#f1f5f9')
    expect(light.axisProps.tick.fill).toBe(light.chrome.axis)
    expect(light.axisProps.stroke).toBe(light.chrome.grid)
  })
})
