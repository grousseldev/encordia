/// <reference types="node" />
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'

const SRC = fileURLToPath(new URL('..', import.meta.url))

/** Every source file that is not a test, a binding, test data or the chart palette. */
function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return entry.name === 'bindings' ? [] : sourceFiles(path)
    if (!/\.(tsx?|css)$/.test(entry.name)) return []
    if (/\.test\.tsx?$/.test(entry.name) || entry.name === 'test-data.ts') return []
    if (entry.name === 'chartPalette.ts') return []
    return [path]
  })
}

/** The stylesheet without its three token blocks, where colour values belong. */
function withoutTokenBlocks(css: string): string {
  return css
    .replace(/@theme \{[^}]*\}/, '')
    .replace(/\[data-theme='light'\] \{[^}]*\}/, '')
    .replace(/\[data-theme='dark'\] \{[^}]*\}/, '')
}

const COLOUR =
  /#[0-9a-fA-F]{3,8}\b(?![\w-])|\b(?:rgba?|hsla?|oklch|oklab)\(|\b(?:bg|text|border|ring|from|via|to|fill|stroke|divide|outline|shadow|decoration)-(?:white|black|slate|gray|zinc|neutral|stone|red|green|blue|orange|amber|yellow|emerald|sky|indigo|violet|purple|pink|rose|cyan|teal|lime|fuchsia)\b/g

/** What the code uses outside comments. Issue references (`#479`) are not colours. */
function colours(path: string): string[] {
  let text = readFileSync(path, 'utf8')
  if (path.endsWith('.css')) text = withoutTokenBlocks(text)
  text = text.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '')
  return (text.match(COLOUR) ?? []).filter((found) => !/^#\d+$/.test(found))
}

describe('the hard-coded colours', () => {
  it('stay in the stylesheet tokens and chartPalette, besides the two whites', () => {
    const found = sourceFiles(SRC)
      .map((path) => ({ path: path.slice(SRC.length), found: colours(path) }))
      .filter((file) => file.found.length > 0)
    expect(found).toEqual([
      { path: 'components/Choice.tsx', found: ['text-white'] },
      { path: 'index.css', found: ['#fff'] },
    ])
  })

  it('leave the React Flow colours to the tokens in both colour modes', () => {
    const css = readFileSync(join(SRC, 'index.css'), 'utf8')
    expect(css).toMatch(/\.react-flow\.light,\s*\.react-flow\.dark \{/)
    expect(css).not.toMatch(/(^|\})\s*\.react-flow\.dark \{/)
  })
})
