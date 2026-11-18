// The pure logic behind the Theme (milestone 11c, spec #479, ADR 0051): its
// `localStorage` key, reading and writing the user's choice, and the rule
// from the choice and the system preference to the applied Theme. A missing
// or corrupt stored value, or a `localStorage` that throws, is System: no
// error, no log. The inline boot script of `index.html` copies this rule.

import { type WidthStorage } from './panelWidth'

export type ThemeChoice = 'system' | 'light' | 'dark'
export type AppliedTheme = 'light' | 'dark'

export const THEME_STORAGE_KEY = 'encordia.theme'

/** The media query System follows. Without `matchMedia`, System is Dark. */
export const LIGHT_PREFERENCE_QUERY = '(prefers-color-scheme: light)'

export function readThemeChoice(storage: WidthStorage | null): ThemeChoice {
  try {
    const raw = storage?.getItem(THEME_STORAGE_KEY)
    return raw === 'light' || raw === 'dark' ? raw : 'system'
  } catch {
    return 'system'
  }
}

export function writeThemeChoice(storage: WidthStorage | null, choice: ThemeChoice) {
  try {
    storage?.setItem(THEME_STORAGE_KEY, choice)
  } catch {
    // Storage blocked or full: the choice just is not kept.
  }
}

export function appliedTheme(choice: ThemeChoice, systemPrefersLight: boolean): AppliedTheme {
  if (choice === 'system') return systemPrefersLight ? 'light' : 'dark'
  return choice
}

/** The choice the icons-only switch moves to: System, Light, Dark, System. */
export function nextThemeChoice(choice: ThemeChoice): ThemeChoice {
  if (choice === 'system') return 'light'
  return choice === 'light' ? 'dark' : 'system'
}
