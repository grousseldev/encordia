/// <reference types="node" />
import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'

const css = readFileSync(new URL('../index.css', import.meta.url), 'utf8')

/** The colour tokens (`--color-*: value`) of the block opened by `selector`. */
function colorTokens(selector: string): Map<string, string> {
  const start = css.indexOf(`${selector} {`)
  if (start < 0) throw new Error(`no ${selector} block`)
  const body = css.slice(start, css.indexOf('\n}', start))
  const tokens = new Map<string, string>()
  for (const [, name, value] of body.matchAll(/(--color-[a-z0-9-]+):\s*([^;]+);/g)) {
    tokens.set(name, value.trim().toLowerCase())
  }
  return tokens
}

describe('the Theme tokens', () => {
  const base = colorTokens('@theme')
  const light = colorTokens("[data-theme='light']")
  const dark = colorTokens("[data-theme='dark']")

  it('are the 14 colour names of the spec', () => {
    expect(base.size).toBe(14)
  })

  it('are the same names in @theme, the light block and the dark block', () => {
    expect([...light.keys()].sort()).toEqual([...base.keys()].sort())
    expect([...dark.keys()].sort()).toEqual([...base.keys()].sort())
  })

  it('give the dark block the values of @theme', () => {
    expect(dark).toEqual(base)
  })

  it('give the light block other values for the surfaces and the text', () => {
    expect(light.get('--color-canvas')).not.toBe(base.get('--color-canvas'))
    expect(light.get('--color-text')).not.toBe(base.get('--color-text'))
  })
})
