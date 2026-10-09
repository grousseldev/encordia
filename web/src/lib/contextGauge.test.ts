import { describe, expect, it } from 'vitest'
import { contextGauge } from './contextGauge'

describe('contextGauge', () => {
  it('is green just below a third of the window', () => {
    const gauge = contextGauge(333_333, 1_000_000)
    expect(gauge).toMatchObject({ percent: 33, level: 'success' })
    expect(gauge?.fill).toBeCloseTo(33.3333, 4)
  })

  it('is orange from exactly a third', () => {
    expect(contextGauge(100, 300)?.level).toBe('warning')
  })

  it('colors by the exact ratio, not the rounded percentage', () => {
    // 33.3% rounds to 33, and 66.6% to 67: neither tells the third it is in.
    expect(contextGauge(333_333, 1_000_000)?.level).toBe('success')
    expect(contextGauge(666_666, 1_000_000)).toMatchObject({ percent: 67, level: 'warning' })
  })

  it('is orange just below two thirds', () => {
    expect(contextGauge(199, 300)?.level).toBe('warning')
  })

  it('is red from exactly two thirds', () => {
    expect(contextGauge(200, 300)?.level).toBe('error')
  })

  it('is green and empty at zero', () => {
    expect(contextGauge(0, 1_000)).toEqual({ percent: 0, fill: 0, level: 'success' })
  })

  it('is exactly full, and red, at the window', () => {
    expect(contextGauge(1_000, 1_000)).toEqual({ percent: 100, fill: 100, level: 'error' })
  })

  it('keeps the real percentage above the window, with a full red bar', () => {
    expect(contextGauge(104, 100)).toEqual({ percent: 104, fill: 100, level: 'error' })
  })

  it('gives nothing but the raw size when the window is unknown', () => {
    expect(contextGauge(51_200, undefined)).toBeNull()
  })
})
