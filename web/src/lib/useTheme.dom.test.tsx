// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import html from '../../index.html?raw'
import script from '../../public/theme-init.js?raw'
import { THEME_STORAGE_KEY } from './themeState'

/** A `localStorage` stand-in, or one that throws. */
function fakeStorage(initial: Record<string, string> = {}, throws = false) {
  const items = new Map(Object.entries(initial))
  return {
    items,
    getItem: (key: string) => {
      if (throws) throw new Error('denied')
      return items.get(key) ?? null
    },
    setItem: (key: string, value: string) => {
      if (throws) throw new Error('denied')
      items.set(key, value)
    },
    removeItem: () => {},
  }
}

/**
 * A `matchMedia` whose `(prefers-color-scheme: light)` answer the test sets;
 * any other query does not match. The query is spelled out here on purpose, so
 * a typo in the app or in the boot script fails the tests.
 */
function fakeMatchMedia(light: boolean) {
  const listeners = new Set<() => void>()
  const otherMedia = {
    matches: false,
    addEventListener: () => {},
    removeEventListener: () => {},
  }
  const media = {
    matches: light,
    addEventListener: (_type: string, listener: () => void) => void listeners.add(listener),
    removeEventListener: (_type: string, listener: () => void) => void listeners.delete(listener),
  }
  return {
    install: () =>
      vi.stubGlobal('matchMedia', (query: string) =>
        query === '(prefers-color-scheme: light)' ? media : otherMedia,
      ),
    change(nextLight: boolean) {
      media.matches = nextLight
      listeners.forEach((listener) => listener())
    },
  }
}

const attribute = () => document.documentElement.getAttribute('data-theme')

/** A fresh store per test: the module keeps one for the whole page. */
async function freshUseTheme() {
  vi.resetModules()
  return (await import('./useTheme')).useTheme
}

beforeEach(() => {
  document.documentElement.removeAttribute('data-theme')
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('useTheme', () => {
  it('is System, hence Dark, with no matchMedia and nothing stored', async () => {
    vi.stubGlobal('localStorage', fakeStorage())
    vi.stubGlobal('matchMedia', undefined)
    const useTheme = await freshUseTheme()
    const { result } = renderHook(() => useTheme())
    expect(result.current.choice).toBe('system')
    expect(result.current.theme).toBe('dark')
    expect(attribute()).toBe('dark')
  })

  it('applies a stored Light choice', async () => {
    vi.stubGlobal('localStorage', fakeStorage({ [THEME_STORAGE_KEY]: 'light' }))
    const useTheme = await freshUseTheme()
    const { result } = renderHook(() => useTheme())
    expect(result.current.choice).toBe('light')
    expect(attribute()).toBe('light')
  })

  it('is System with a storage that throws', async () => {
    vi.stubGlobal('localStorage', fakeStorage({}, true))
    const useTheme = await freshUseTheme()
    const { result } = renderHook(() => useTheme())
    expect(result.current.choice).toBe('system')
    act(() => result.current.setChoice('light'))
    expect(attribute()).toBe('light')
  })

  it('applies and stores a new choice at once', async () => {
    const storage = fakeStorage()
    vi.stubGlobal('localStorage', storage)
    const useTheme = await freshUseTheme()
    const { result } = renderHook(() => useTheme())
    act(() => result.current.setChoice('light'))
    expect(result.current.theme).toBe('light')
    expect(attribute()).toBe('light')
    expect(storage.items.get(THEME_STORAGE_KEY)).toBe('light')
  })

  it('keeps the choice after a reload', async () => {
    const storage = fakeStorage()
    vi.stubGlobal('localStorage', storage)
    const first = renderHook(await freshUseTheme())
    act(() => first.result.current.setChoice('dark'))
    first.unmount()
    document.documentElement.removeAttribute('data-theme')
    const second = renderHook(await freshUseTheme())
    expect(second.result.current.choice).toBe('dark')
    expect(attribute()).toBe('dark')
  })

  it('follows the system preference live while System', async () => {
    vi.stubGlobal('localStorage', fakeStorage())
    const media = fakeMatchMedia(false)
    media.install()
    const useTheme = await freshUseTheme()
    const { result } = renderHook(() => useTheme())
    expect(attribute()).toBe('dark')
    act(() => media.change(true))
    expect(result.current.theme).toBe('light')
    expect(attribute()).toBe('light')
    act(() => media.change(false))
    expect(attribute()).toBe('dark')
  })

  it.each(['light', 'dark'] as const)('ignores the system preference when %s is forced', async (forced) => {
    vi.stubGlobal('localStorage', fakeStorage({ [THEME_STORAGE_KEY]: forced }))
    const media = fakeMatchMedia(false)
    media.install()
    const useTheme = await freshUseTheme()
    renderHook(() => useTheme())
    act(() => media.change(true))
    act(() => media.change(false))
    expect(attribute()).toBe(forced)
  })
})

describe('the boot script (public/theme-init.js, loaded by index.html)', () => {
  function boot() {
    new Function(script)()
  }

  it('is loaded from a file: the Content-Security-Policy allows no inline script', () => {
    expect(html).toContain('<script src="/theme-init.js"></script>')
    expect(/<script(?![^>]*\bsrc=)[^>]*>/.test(html)).toBe(false)
  })

  it('sets data-theme to light with a stored light', () => {
    vi.stubGlobal('localStorage', fakeStorage({ [THEME_STORAGE_KEY]: 'light' }))
    boot()
    expect(attribute()).toBe('light')
  })

  it('follows a light system preference while System', () => {
    vi.stubGlobal('localStorage', fakeStorage())
    fakeMatchMedia(true).install()
    boot()
    expect(attribute()).toBe('light')
  })

  it('throws nothing with a throwing storage and no matchMedia, and the page is dark', () => {
    vi.stubGlobal('localStorage', fakeStorage({}, true))
    vi.stubGlobal('matchMedia', undefined)
    expect(boot).not.toThrow()
    expect(attribute()).toBe('dark')
  })
})
