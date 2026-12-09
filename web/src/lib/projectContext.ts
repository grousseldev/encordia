// What the Project context tab does with the entries it was given (milestone
// 13): the values its filters offer, the filtering itself and the freshness
// line. The server reads the files; every choice here is made in the browser.

import type { ContextEntry } from '../bindings/ContextEntry'
import type { ContextFreshness } from '../bindings/ContextFreshness'
import { plural } from './format'

export interface ContextFilters {
  /** One `kind`, or `null` for every kind. */
  kind: string | null
  /** Areas an entry must all list (AND). */
  areas: string[]
  /** Text looked for, case-insensitively, in the title and the body. */
  search: string
  /** One entry's file name, or `null` for every entry. */
  file: string | null
}

export const NO_FILTERS: ContextFilters = { kind: null, areas: [], search: '', file: null }

/** The file name of the entry a `state.md` link points at (`entries/<file>.md`,
 * with or without `./`, percent-encoded or not), or `null` for any other link. */
export function entryFileOfLink(href: string): string | null {
  const match = /^(?:\.\/)?entries\/([^/?#]+\.md)$/.exec(href)
  if (match === null) return null
  try {
    return decodeURIComponent(match[1])
  } catch {
    return null
  }
}

/** The distinct values, sorted, that `pick` reads from the entries. */
export function distinctValues(
  entries: ContextEntry[],
  pick: (entry: ContextEntry) => string | null | string[],
): string[] {
  const values = new Set<string>()
  for (const entry of entries) {
    const picked = pick(entry)
    if (Array.isArray(picked)) picked.forEach((value) => values.add(value))
    else if (picked !== null) values.add(picked)
  }
  return [...values].sort()
}

/** A filter in force, as a removable badge of the tab. */
export interface ActiveFilter {
  /** Unique among the active filters. */
  id: string
  /** The badge's text. */
  label: string
  /** What its × button is called. */
  removeLabel: string
  /** The filters without this one. */
  remove: (filters: ContextFilters) => ContextFilters
}

/** The filters in force, in the order kind, areas, search, entry: a blank
 * search is none. `entries` gives the title of the filtered entry (its file
 * name when it is gone). */
export function activeFilters(filters: ContextFilters, entries: ContextEntry[]): ActiveFilter[] {
  const active: ActiveFilter[] = []
  if (filters.kind !== null) {
    active.push({
      id: 'kind',
      label: `Kind: ${filters.kind}`,
      removeLabel: 'Remove the kind filter',
      remove: (current) => ({ ...current, kind: null }),
    })
  }
  for (const area of filters.areas) {
    active.push({
      id: `area:${area}`,
      label: `Area: ${area}`,
      removeLabel: `Remove the area ${area}`,
      remove: (current) => ({ ...current, areas: current.areas.filter((name) => name !== area) }),
    })
  }
  if (filters.search.trim() !== '') {
    active.push({
      id: 'search',
      label: `Search: "${filters.search.trim()}"`,
      removeLabel: 'Clear the search',
      remove: (current) => ({ ...current, search: '' }),
    })
  }
  if (filters.file !== null) {
    const title = entries.find((entry) => entry.file_name === filters.file)?.title
    active.push({
      id: 'file',
      label: `Entry: ${title ?? filters.file}`,
      removeLabel: 'Clear the entry filter',
      remove: (current) => ({ ...current, file: null }),
    })
  }
  return active
}

/** The entries that pass every filter, in their given order (newest first). */
export function filterEntries(entries: ContextEntry[], filters: ContextFilters): ContextEntry[] {
  const needle = filters.search.trim().toLowerCase()
  return entries.filter(
    (entry) =>
      (filters.file === null || entry.file_name === filters.file) &&
      (filters.kind === null || entry.kind === filters.kind) &&
      filters.areas.every((area) => entry.areas.includes(area)) &&
      (needle === '' ||
        entry.title.toLowerCase().includes(needle) ||
        entry.body.toLowerCase().includes(needle)),
  )
}

/** `3 minutes ago`, `2 days ago`; `just now` under a minute. `null` when the
 * instant is not a date. */
export function relativeTime(instant: string, now: Date): string | null {
  const then = new Date(instant).getTime()
  if (Number.isNaN(then)) return null
  const seconds = Math.max(0, Math.round((now.getTime() - then) / 1000))
  if (seconds < 60) return 'just now'
  const units: [number, string][] = [
    [60 * 60 * 24 * 365, 'year'],
    [60 * 60 * 24 * 30, 'month'],
    [60 * 60 * 24, 'day'],
    [60 * 60, 'hour'],
    [60, 'minute'],
  ]
  for (const [size, name] of units) {
    if (seconds >= size) return `${plural(Math.floor(seconds / size), name)} ago`
  }
  return 'just now'
}

/** The freshness line of `state.md`: when it was generated (the date and
 * time, then how long ago) and how many Workflows are done since, or that
 * both are unknown. `locale` is the browser's when omitted. */
export function freshnessLine(
  freshness: ContextFreshness,
  now: Date,
  locale?: string,
): { text: string; title: string | null } {
  const relative = freshness.generated === null ? null : relativeTime(freshness.generated, now)
  if (freshness.generated === null || relative === null) {
    return { text: 'Freshness unknown: state.md has no generated time.', title: null }
  }
  const absolute = new Date(freshness.generated).toLocaleString(locale, {
    day: 'numeric',
    month: 'short',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
  const since = freshness.workflows_done_since
  const done = since === null ? '' : ` · ${plural(since, 'Workflow')} done since`
  return { text: `Generated ${absolute} (${relative})${done}`, title: freshness.generated }
}
