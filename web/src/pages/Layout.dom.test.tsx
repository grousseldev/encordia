// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { THEME_STORAGE_KEY } from '../lib/themeState'

vi.mock('../lib/api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../lib/api')>()),
  fetchSubscriptions: () => new Promise(() => {}),
}))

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
 * a typo in the app fails the tests.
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
  vi.stubGlobal('matchMedia', (query: string) =>
    query === '(prefers-color-scheme: light)' ? media : otherMedia,
  )
  return (nextLight: boolean) => {
    media.matches = nextLight
    listeners.forEach((listener) => listener())
  }
}

const attribute = () => document.documentElement.getAttribute('data-theme')

/** A fresh page: the Theme store is module level, so every module is reloaded. */
async function page() {
  vi.resetModules()
  const rtl = await import('@testing-library/react')
  const { MemoryRouter } = await import('react-router')
  const { QueryClient, QueryClientProvider } = await import('@tanstack/react-query')
  const { Layout } = await import('./Layout')
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const mount = () =>
    rtl.render(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>
          <Layout />
        </MemoryRouter>
      </QueryClientProvider>,
    )
  return { ...rtl, mount }
}

beforeEach(() => {
  document.documentElement.removeAttribute('data-theme')
  vi.stubGlobal('matchMedia', undefined)
  vi.stubGlobal('innerWidth', 1280)
})

afterEach(async () => {
  ;(await import('@testing-library/react')).cleanup()
  vi.unstubAllGlobals()
})

describe('the Theme switch of the sidebar, full', () => {
  it('shows System, Light and Dark with System pressed, and Light applies at once', async () => {
    const storage = fakeStorage()
    vi.stubGlobal('localStorage', storage)
    const { mount, screen, fireEvent } = await page()
    mount()

    const group = screen.getByRole('group', { name: 'Theme' })
    const button = (name: string) => screen.getByRole('button', { name })
    expect(group.querySelectorAll('button')).toHaveLength(3)
    expect(button('System').getAttribute('aria-pressed')).toBe('true')
    expect(button('Light').getAttribute('aria-pressed')).toBe('false')
    expect(button('Dark').getAttribute('title')).toBe('Dark')

    fireEvent.click(button('Light'))

    expect(button('Light').getAttribute('aria-pressed')).toBe('true')
    expect(button('System').getAttribute('aria-pressed')).toBe('false')
    expect(attribute()).toBe('light')
    expect(storage.items.get(THEME_STORAGE_KEY)).toBe('light')
  })

  it('sits right above the Subscriptions button', async () => {
    vi.stubGlobal('localStorage', fakeStorage())
    const { mount, screen } = await page()
    mount()

    const group = screen.getByRole('group', { name: 'Theme' })
    expect(group.nextElementSibling?.textContent).toContain('Subscriptions')
  })

  it('keeps the choice after a reload', async () => {
    const storage = fakeStorage()
    vi.stubGlobal('localStorage', storage)
    const first = await page()
    const view = first.mount()
    first.fireEvent.click(first.screen.getByRole('button', { name: 'Dark' }))
    view.unmount()
    document.documentElement.removeAttribute('data-theme')

    const second = await page()
    second.mount()

    expect(second.screen.getByRole('button', { name: 'Dark' }).getAttribute('aria-pressed')).toBe('true')
    expect(attribute()).toBe('dark')
  })
})

describe('the Theme switch of the sidebar, icons only', () => {
  async function cycle() {
    const { mount, screen, fireEvent } = await page()
    mount()
    const button = () => screen.getByRole('button', { name: /^Theme: / })
    const click = () => fireEvent.click(button())
    return { button, click, screen }
  }

  it('is one button cycling Light, Dark, System when the sidebar is collapsed', async () => {
    vi.stubGlobal('localStorage', fakeStorage({ 'encordia.sidebar': 'collapsed' }))
    const { button, click, screen } = await cycle()

    expect(screen.queryByRole('group', { name: 'Theme' })).toBeNull()
    expect(button().getAttribute('title')).toBe('Theme: System')
    click()
    expect(button().getAttribute('title')).toBe('Theme: Light')
    expect(attribute()).toBe('light')
    click()
    expect(button().getAttribute('title')).toBe('Theme: Dark')
    expect(attribute()).toBe('dark')
    click()
    expect(button().getAttribute('title')).toBe('Theme: System')
  })

  it('is the same single button in a window 800 to 1024 px wide', async () => {
    vi.stubGlobal('localStorage', fakeStorage())
    vi.stubGlobal('innerWidth', 900)
    const { button, click } = await cycle()

    expect(button().getAttribute('aria-label')).toBe('Theme: System')
    click()
    expect(attribute()).toBe('light')
  })
})

describe('the Theme switch and the system preference', () => {
  it('follows a change of the system preference while System', async () => {
    vi.stubGlobal('localStorage', fakeStorage())
    const change = fakeMatchMedia(false)
    const { mount } = await page()
    mount()
    expect(attribute()).toBe('dark')

    const { act } = await import('@testing-library/react')
    act(() => change(true))

    expect(attribute()).toBe('light')
  })

  it.each(['light', 'dark'] as const)('ignores it when %s is chosen', async (forced) => {
    vi.stubGlobal('localStorage', fakeStorage({ [THEME_STORAGE_KEY]: forced }))
    const change = fakeMatchMedia(false)
    const { mount } = await page()
    mount()

    const { act } = await import('@testing-library/react')
    act(() => change(true))
    act(() => change(false))

    expect(attribute()).toBe(forced)
  })
})

describe('the Theme switch with a broken storage', () => {
  it('is System with a corrupt stored value', async () => {
    vi.stubGlobal('localStorage', fakeStorage({ [THEME_STORAGE_KEY]: 'blue' }))
    const { mount, screen } = await page()
    mount()

    expect(screen.getByRole('button', { name: 'System' }).getAttribute('aria-pressed')).toBe('true')
    expect(attribute()).toBe('dark')
  })

  it('is System with a storage that throws, and a click still applies', async () => {
    vi.stubGlobal('localStorage', fakeStorage({}, true))
    const { mount, screen, fireEvent } = await page()
    mount()

    expect(screen.getByRole('button', { name: 'System' }).getAttribute('aria-pressed')).toBe('true')
    fireEvent.click(screen.getByRole('button', { name: 'Light' }))
    expect(attribute()).toBe('light')
  })
})
