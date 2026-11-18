// The Theme of the page (milestone 11c, spec #479, ADR 0051), on one module
// level store shared by the whole page: no provider, so a component rendered
// alone gets System, which is Dark without `matchMedia`. The applied Theme is
// the `data-theme` attribute of `<html>`; the boot script of `index.html` sets
// it before the first paint, and the store sets it again when it starts.
// While the choice is System a change of the system preference follows live.
// No sync between tabs: another tab picks the choice up at its next load.

import { useSyncExternalStore } from 'react'
import { browserStorage } from './panelWidth'
import {
  appliedTheme,
  LIGHT_PREFERENCE_QUERY,
  readThemeChoice,
  writeThemeChoice,
  type AppliedTheme,
  type ThemeChoice,
} from './themeState'

export type ThemeState = { choice: ThemeChoice; theme: AppliedTheme }

let query: MediaQueryList | null = null
let current: ThemeState | null = null
const listeners = new Set<() => void>()

function lightQuery(): MediaQueryList | null {
  try {
    return typeof window === 'undefined' || typeof window.matchMedia !== 'function'
      ? null
      : window.matchMedia(LIGHT_PREFERENCE_QUERY)
  } catch {
    return null
  }
}

function compute(choice: ThemeChoice): ThemeState {
  return { choice, theme: appliedTheme(choice, query?.matches ?? false) }
}

function publish(next: ThemeState) {
  current = next
  if (typeof document !== 'undefined') {
    document.documentElement.setAttribute('data-theme', next.theme)
  }
  listeners.forEach((listener) => listener())
}

function store(): ThemeState {
  if (current === null) {
    query = lightQuery()
    query?.addEventListener('change', () => {
      if (current?.choice === 'system') publish(compute('system'))
    })
    publish(compute(readThemeChoice(browserStorage())))
  }
  return current as ThemeState
}

function subscribe(listener: () => void) {
  store()
  listeners.add(listener)
  return () => void listeners.delete(listener)
}

/** Starts the store: sets `data-theme` and follows the system preference. */
export function startTheme() {
  store()
}

function setChoice(choice: ThemeChoice) {
  store()
  writeThemeChoice(browserStorage(), choice)
  publish(compute(choice))
}

export function useTheme(): ThemeState & { setChoice: (choice: ThemeChoice) => void } {
  const state = useSyncExternalStore(subscribe, store, store)
  return { ...state, setChoice }
}
