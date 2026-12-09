import { describe, expect, it } from 'vitest'
import {
  ARROW_STEP,
  arrowWidth,
  clampWidth,
  clearStoredWidth,
  panelStorageKey,
  readStoredOpen,
  readStoredWidth,
  writeStoredOpen,
  writeStoredWidth,
} from './panelWidth'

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

describe('clampWidth', () => {
  it('keeps a width inside the bounds', () => {
    expect(clampWidth(500, 384, 1600)).toBe(500)
  })

  it('never goes below the minimum', () => {
    expect(clampWidth(100, 384, 1600)).toBe(384)
  })

  it('never goes above 70 % of the window', () => {
    expect(clampWidth(2000, 384, 1000)).toBe(700)
  })

  it('lets the minimum win in a window too small for it', () => {
    expect(clampWidth(500, 384, 400)).toBe(384)
  })
})

describe('readStoredWidth', () => {
  it('reads a valid stored width', () => {
    expect(readStoredWidth(memoryStorage({ k: '512' }), 'k')).toBe(512)
  })

  it('is null for a missing value, a corrupt one or a negative one', () => {
    expect(readStoredWidth(memoryStorage(), 'k')).toBeNull()
    expect(readStoredWidth(memoryStorage({ k: 'wide' }), 'k')).toBeNull()
    expect(readStoredWidth(memoryStorage({ k: '' }), 'k')).toBeNull()
    expect(readStoredWidth(memoryStorage({ k: '-40' }), 'k')).toBeNull()
    expect(readStoredWidth(memoryStorage({ k: 'Infinity' }), 'k')).toBeNull()
  })

  it('is null without a storage or with one that throws', () => {
    expect(readStoredWidth(null, 'k')).toBeNull()
    expect(readStoredWidth(throwingStorage, 'k')).toBeNull()
  })
})

describe('writeStoredWidth and clearStoredWidth', () => {
  it('store the width as whole pixels and remove it', () => {
    const storage = memoryStorage()
    writeStoredWidth(storage, 'k', 512.4)
    expect(readStoredWidth(storage, 'k')).toBe(512)
    clearStoredWidth(storage, 'k')
    expect(readStoredWidth(storage, 'k')).toBeNull()
  })

  it('swallow a storage that throws or is missing', () => {
    expect(() => writeStoredWidth(throwingStorage, 'k', 500)).not.toThrow()
    expect(() => clearStoredWidth(throwingStorage, 'k')).not.toThrow()
    expect(() => writeStoredWidth(null, 'k', 500)).not.toThrow()
    expect(() => clearStoredWidth(null, 'k')).not.toThrow()
  })
})

describe('arrowWidth', () => {
  it('widens by 16 px on Left and narrows by 16 px on Right', () => {
    expect(ARROW_STEP).toBe(16)
    expect(arrowWidth(500, 'ArrowLeft', 384, 1600)).toBe(516)
    expect(arrowWidth(500, 'ArrowRight', 384, 1600)).toBe(484)
  })

  it('stays inside the bounds', () => {
    expect(arrowWidth(390, 'ArrowRight', 384, 1600)).toBe(384)
    expect(arrowWidth(695, 'ArrowLeft', 384, 1000)).toBe(700)
  })
})

describe('panelStorageKey', () => {
  it('gives each panel type its own key', () => {
    const keys = (['session', 'template', 'workflow', 'terminal', 'context'] as const).map(
      panelStorageKey,
    )
    expect(new Set(keys).size).toBe(5)
  })
})

describe('readStoredOpen and writeStoredOpen', () => {
  it('keep the open flag', () => {
    const storage = memoryStorage()
    expect(readStoredOpen(storage, 'k')).toBeNull()
    writeStoredOpen(storage, 'k', false)
    expect(readStoredOpen(storage, 'k')).toBe(false)
    writeStoredOpen(storage, 'k', true)
    expect(readStoredOpen(storage, 'k')).toBe(true)
  })

  it('are null for a corrupt value, and swallow a storage that throws or is missing', () => {
    expect(readStoredOpen(memoryStorage({ k: 'maybe' }), 'k')).toBeNull()
    expect(readStoredOpen(throwingStorage, 'k')).toBeNull()
    expect(readStoredOpen(null, 'k')).toBeNull()
    expect(() => writeStoredOpen(throwingStorage, 'k', true)).not.toThrow()
    expect(() => writeStoredOpen(null, 'k', true)).not.toThrow()
  })
})
