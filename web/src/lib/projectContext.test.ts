import { describe, expect, it } from 'vitest'
import type { ContextEntry } from '../bindings/ContextEntry'
import { activeFilters, entryFileOfLink, filterEntries, freshnessLine, NO_FILTERS } from './projectContext'

describe('freshnessLine', () => {
  const now = new Date('2026-12-09T12:00:00Z')

  it('gives the generated date and time, how long ago, and the Workflows done since', () => {
    const line = freshnessLine(
      { generated: '2026-12-09T10:00:00Z', workflows_done_since: 3 },
      now,
      'en-GB',
    )

    expect(line.text).toMatch(
      /^Generated \d{1,2} Dec 2026, \d{2}:\d{2} \(2 hours ago\) · 3 Workflows done since$/,
    )
    expect(line.title).toBe('2026-12-09T10:00:00Z')
  })

  it('leaves out the Workflows when their count is unknown', () => {
    const line = freshnessLine(
      { generated: '2026-12-09T11:59:30Z', workflows_done_since: null },
      now,
      'en-GB',
    )

    expect(line.text).toMatch(/^Generated \d{1,2} Dec 2026, \d{2}:\d{2} \(just now\)$/)
  })

  it('says the freshness is unknown without a generated time', () => {
    const line = freshnessLine({ generated: null, workflows_done_since: null }, now, 'en-GB')

    expect(line).toEqual({
      text: 'Freshness unknown: state.md has no generated time.',
      title: null,
    })
  })
})

describe('filterEntries', () => {
  const entry = (file_name: string, over: Partial<ContextEntry> = {}): ContextEntry => ({
    file_name,
    title: file_name,
    date: null,
    kind: 'change',
    milestone: null,
    refs: [],
    areas: [],
    body: '',
    front_matter: true,
    too_large: false,
    ...over,
  })
  const entries = [entry('a.md'), entry('b.md', { kind: 'adr' }), entry('c.md')]

  it('keeps only the entry of a file', () => {
    const names = filterEntries(entries, { ...NO_FILTERS, file: 'b.md' }).map((e) => e.file_name)

    expect(names).toEqual(['b.md'])
  })

  it('combines the file with the other filters', () => {
    expect(filterEntries(entries, { ...NO_FILTERS, file: 'b.md', kind: 'change' })).toEqual([])
  })

  it('keeps every entry without a file', () => {
    expect(filterEntries(entries, NO_FILTERS)).toHaveLength(3)
  })
})

describe('activeFilters', () => {
  const entries = [{ file_name: 'a.md', title: 'Parser rewrite' } as ContextEntry]

  it('is empty without a filter, and a blank search is none', () => {
    expect(activeFilters(NO_FILTERS, entries)).toEqual([])
    expect(activeFilters({ ...NO_FILTERS, search: '   ' }, entries)).toEqual([])
  })

  it('describes every filter in force, one badge per area', () => {
    const active = activeFilters(
      { kind: 'adr', areas: ['core', 'web'], search: ' parser ', file: 'a.md' },
      entries,
    )

    expect(active.map((filter) => filter.label)).toEqual([
      'Kind: adr',
      'Area: core',
      'Area: web',
      'Search: "parser"',
      'Entry: Parser rewrite',
    ])
    expect(active.map((filter) => filter.removeLabel)).toEqual([
      'Remove the kind filter',
      'Remove the area core',
      'Remove the area web',
      'Clear the search',
      'Clear the entry filter',
    ])
    expect(new Set(active.map((filter) => filter.id)).size).toBe(5)
  })

  it('names the entry by its file when it is gone', () => {
    const [filter] = activeFilters({ ...NO_FILTERS, file: 'zzz.md' }, entries)

    expect(filter.label).toBe('Entry: zzz.md')
  })

  it('removes just its own filter', () => {
    const all = { kind: 'adr', areas: ['core', 'web'], search: 'parser', file: 'a.md' }
    const removed = activeFilters(all, entries).map((filter) => filter.remove(all))

    expect(removed[0]).toEqual({ ...all, kind: null })
    expect(removed[1]).toEqual({ ...all, areas: ['web'] })
    expect(removed[2]).toEqual({ ...all, areas: ['core'] })
    expect(removed[3]).toEqual({ ...all, search: '' })
    expect(removed[4]).toEqual({ ...all, file: null })
  })
})

describe('entryFileOfLink', () => {
  it('reads the file of a link to an entry', () => {
    expect(entryFileOfLink('entries/2026-12-08-x.md')).toBe('2026-12-08-x.md')
    expect(entryFileOfLink('./entries/2026-12-08-x.md')).toBe('2026-12-08-x.md')
    expect(entryFileOfLink('entries/a%20b.md')).toBe('a b.md')
  })

  it('gives null for any other link', () => {
    for (const href of ['entries/', 'entries/x.txt', '../entries/x.md', 'entries/a/b.md', 'entries/%E0.md']) {
      expect(entryFileOfLink(href)).toBeNull()
    }
  })
})
