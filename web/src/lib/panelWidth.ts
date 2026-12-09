// The pure logic behind `ResizablePanel` (spec #189): the bounds of a side
// panel's width, its `localStorage` key per panel type, reading and writing
// the stored width, and the keyboard step. A missing or corrupt stored
// value, or a `localStorage` that throws, is the default width: no error,
// no log. The Project context tab's open or closed entries panel is kept the
// same way.

/** The side panels, each with its own stored width. */
export type PanelKind = 'session' | 'template' | 'workflow' | 'terminal' | 'context'

/** What a Left or Right key changes the width by, in px. */
export const ARROW_STEP = 16

/** The widest a panel gets, as a fraction of the window's width. */
export const MAX_WIDTH_FRACTION = 0.7

/** The part of `Storage` the panels use, so a test can pass a stand-in. */
export type WidthStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

export function panelStorageKey(kind: PanelKind): string {
  return `encordia.panelWidth.${kind}`
}

/** The widest a panel may be in a window `viewport` px wide: 70 % of it, but
 * never less than the minimum (a tiny window keeps the minimum). */
export function maxWidth(min: number, viewport: number): number {
  return Math.max(min, Math.floor(viewport * MAX_WIDTH_FRACTION))
}

/** Brings `width` back into `[min, 70 % of the window]`. */
export function clampWidth(width: number, min: number, viewport: number): number {
  return Math.min(Math.max(width, min), maxWidth(min, viewport))
}

/** The Left key widens the panel (its handle moves left), Right narrows it. */
export function arrowWidth(
  width: number,
  key: 'ArrowLeft' | 'ArrowRight',
  min: number,
  viewport: number,
): number {
  const delta = key === 'ArrowLeft' ? ARROW_STEP : -ARROW_STEP
  return clampWidth(width + delta, min, viewport)
}

/** The browser's `localStorage`, or null where there is none (a test) or
 * where reaching it throws (storage blocked). */
export function browserStorage(): WidthStorage | null {
  try {
    return typeof window === 'undefined' ? null : window.localStorage
  } catch {
    return null
  }
}

/** The stored width, or null for no value, a corrupt one (not a finite
 * number), a non-positive one, or a storage that throws. */
export function readStoredWidth(storage: WidthStorage | null, key: string): number | null {
  try {
    const raw = storage?.getItem(key)
    if (raw === null || raw === undefined) return null
    const width = Number(raw)
    return Number.isFinite(width) && width > 0 ? width : null
  } catch {
    return null
  }
}

export function writeStoredWidth(storage: WidthStorage | null, key: string, width: number) {
  try {
    storage?.setItem(key, String(Math.round(width)))
  } catch {
    // Storage blocked or full: the width just is not kept.
  }
}

export function clearStoredWidth(storage: WidthStorage | null, key: string) {
  try {
    storage?.removeItem(key)
  } catch {
    // Storage blocked: nothing to remove.
  }
}

/** Where the Project context tab keeps whether its entries panel is open. */
export const CONTEXT_ENTRIES_OPEN_KEY = 'encordia.contextEntriesOpen'

/** The stored open flag, or null for no value, a corrupt one or a storage that throws. */
export function readStoredOpen(storage: WidthStorage | null, key: string): boolean | null {
  try {
    const raw = storage?.getItem(key)
    return raw === 'true' ? true : raw === 'false' ? false : null
  } catch {
    return null
  }
}

export function writeStoredOpen(storage: WidthStorage | null, key: string, open: boolean) {
  try {
    storage?.setItem(key, String(open))
  } catch {
    // Storage blocked or full: the choice just is not kept.
  }
}

/** A panel is open by default on a wide screen (`lg`), and where the window
 * cannot say (a test) too. */
export function openByDefault(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return true
  return window.matchMedia('(min-width: 1024px)').matches
}
