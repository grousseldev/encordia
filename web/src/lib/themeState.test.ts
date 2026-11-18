import { describe, expect, it } from 'vitest'
import {
  appliedTheme,
  nextThemeChoice,
  readThemeChoice,
  THEME_STORAGE_KEY,
  writeThemeChoice,
  type ThemeChoice,
} from './themeState'

/** A `Storage` stand-in holding strings. */
function memoryStorage(initial: Record<string, string> = {}) {
  const items = new Map(Object.entries(initial))
  return {
    items,
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => void items.set(key, value),
    removeItem: (key: string) => void items.delete(key),
  }
}

const throwingStorage = {
  getItem: () => {
    throw new Error('denied')
  },
  setItem: () => {
    throw new Error('denied')
  },
  removeItem: () => {
    throw new Error('denied')
  },
}

describe('readThemeChoice', () => {
  it.each(['system', 'light', 'dark'] as const)('reads a stored %s', (choice) => {
    expect(readThemeChoice(memoryStorage({ [THEME_STORAGE_KEY]: choice }))).toBe(choice)
  })

  it('is System when nothing is stored', () => {
    expect(readThemeChoice(memoryStorage())).toBe('system')
  })

  it('is System for a corrupt value', () => {
    expect(readThemeChoice(memoryStorage({ [THEME_STORAGE_KEY]: 'blue' }))).toBe('system')
  })

  it('is System without a storage or with one that throws', () => {
    expect(readThemeChoice(null)).toBe('system')
    expect(readThemeChoice(throwingStorage)).toBe('system')
  })
})

describe('writeThemeChoice', () => {
  it.each(['system', 'light', 'dark'] as const)('keeps %s for the next read', (choice) => {
    const storage = memoryStorage()
    writeThemeChoice(storage, choice)
    expect(storage.items.get(THEME_STORAGE_KEY)).toBe(choice)
    expect(readThemeChoice(storage)).toBe(choice)
  })

  it('ignores a storage that throws or is missing', () => {
    expect(() => writeThemeChoice(throwingStorage, 'light')).not.toThrow()
    expect(() => writeThemeChoice(null, 'light')).not.toThrow()
  })
})

describe('appliedTheme', () => {
  it.each([
    ['system', true, 'light'],
    ['system', false, 'dark'],
    ['light', true, 'light'],
    ['light', false, 'light'],
    ['dark', true, 'dark'],
    ['dark', false, 'dark'],
  ] as const)('%s with a light system preference of %s is %s', (choice, prefersLight, expected) => {
    expect(appliedTheme(choice, prefersLight)).toBe(expected)
  })
})

describe('nextThemeChoice', () => {
  it('cycles System, Light, Dark, System', () => {
    const seen: ThemeChoice[] = []
    let choice: ThemeChoice = 'system'
    for (let i = 0; i < 4; i++) {
      choice = nextThemeChoice(choice)
      seen.push(choice)
    }
    expect(seen).toEqual(['light', 'dark', 'system', 'light'])
  })
})
