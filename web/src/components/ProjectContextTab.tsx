// The project page's Project context tab (milestone 13). Main area: a
// freshness line, `state.md` as Markdown (a link to an entry filters the list
// on it and opens the panel) and `tools.md` in a collapsed section. Right, in
// a resizable side panel a button hides or shows (the choice is kept in
// `localStorage`, open by default on a wide screen): the entries (newest
// first) with a kind filter, an areas filter (AND), a text search and each
// entry opened as Markdown. Read only: the refresh is a Workflow run from the
// Overview tab. The read belongs to the page around it
// (`ProjectPage`); `null` is a first read not answered yet. The filtering is
// `lib/projectContext`'s.

import { useState } from 'react'
import { Link } from 'react-router'
import type { ProjectContext } from '../bindings/ProjectContext'
import { projectPath } from '../lib/format'
import {
  browserStorage,
  CONTEXT_ENTRIES_OPEN_KEY,
  openByDefault,
  readStoredOpen,
  writeStoredOpen,
} from '../lib/panelWidth'
import {
  distinctValues,
  entryFileOfLink,
  filterEntries,
  freshnessLine,
  NO_FILTERS,
  type ContextFilters,
} from '../lib/projectContext'
import { MarkdownText } from './MarkdownText'
import { ResizablePanel } from './ResizablePanel'

const GUIDE_URL = 'https://github.com/grousseldev/encordia/blob/main/docs/guide.md#project-context'

const ENTRIES_ID = 'context-entries'

// On a wide screen the main area and the entries panel scroll on their own.
const MAIN = 'min-w-0 flex-1 lg:max-h-[calc(100vh-12rem)] lg:overflow-y-auto lg:pr-4'
const PANEL =
  'self-start overflow-y-auto border-l border-border p-4 text-sm max-h-[calc(100vh-12rem)] sticky top-4'

export interface ProjectContextTabProps {
  /** The project's id: where the refresh message leads (its Overview). */
  projectId: number
  /** The Project context; `null` until the first read. */
  context: ProjectContext | null
  /** A message when the read failed, else `null`. */
  error: string | null
}

export function ProjectContextTab({ projectId, context, error }: ProjectContextTabProps) {
  const [filters, setFilters] = useState<ContextFilters>(NO_FILTERS)
  const [openFile, setOpenFile] = useState<string | null>(null)
  const [panelOpen, setPanelOpen] = useState(
    () => readStoredOpen(browserStorage(), CONTEXT_ENTRIES_OPEN_KEY) ?? openByDefault(),
  )

  if (error !== null) return <p className="mt-6 text-danger">{error}</p>
  if (context === null) return <p className="mt-6 text-muted">Loading the Project context…</p>
  if (!context.installed) {
    return (
      <section className="mt-6">
        <p className="text-muted">
          This project has no Project context yet (no <code>.encordia/context/</code> directory).{' '}
          <a href={GUIDE_URL} target="_blank" rel="noreferrer" className="underline">
            Read how to set one up in the guide
          </a>
          .
        </p>
      </section>
    )
  }

  const kinds = distinctValues(context.entries, (entry) => entry.kind)
  const areas = distinctValues(context.entries, (entry) => entry.areas)
  const shown = filterEntries(context.entries, filters)
  const freshness = freshnessLine(context.freshness, new Date())
  const filteredEntry = context.entries.find((entry) => entry.file_name === filters.file)
  const toggleArea = (area: string) =>
    setFilters((current) => ({
      ...current,
      areas: current.areas.includes(area)
        ? current.areas.filter((name) => name !== area)
        : [...current.areas, area],
    }))
  const togglePanel = () => {
    writeStoredOpen(browserStorage(), CONTEXT_ENTRIES_OPEN_KEY, !panelOpen)
    setPanelOpen(!panelOpen)
  }
  // A relative link of `state.md` that is not one of the entries does nothing.
  const showEntry = (href: string) => {
    const file = entryFileOfLink(href)
    if (file === null || !context.entries.some((entry) => entry.file_name === file)) return
    setFilters({ ...NO_FILTERS, file })
    setOpenFile(file)
    setPanelOpen(true)
  }

  return (
    <section className="mt-6 flex items-start gap-6">
      <div className={MAIN}>
        <div className="flex items-start justify-between gap-4">
          <div>
            <p className="text-sm text-muted">
              <span title={freshness.title ?? undefined}>{freshness.text}</span>
            </p>
            <p className="mt-1 text-sm text-muted">
              Run the dedicated workflow to trigger the refresh of the context (from the{' '}
              <Link to={projectPath(projectId)} className="underline">
                Overview
              </Link>{' '}
              tab).
            </p>
          </div>
          <button
            type="button"
            aria-expanded={panelOpen}
            aria-controls={ENTRIES_ID}
            onClick={togglePanel}
            className="shrink-0 rounded border border-border px-2 py-1 text-sm text-muted hover:text-text"
          >
            {panelOpen ? 'Hide entries' : 'Show entries'}
          </button>
        </div>

        <h2 className="mt-6 font-display text-lg font-semibold">State</h2>
        {context.state === null ? (
          <p className="mt-2 text-muted">No readable state.md.</p>
        ) : (
          <MarkdownText text={context.state} className="mt-2" onLocalLink={showEntry} />
        )}

        {context.tools !== null && (
          <details className="mt-6">
            <summary className="cursor-pointer font-display text-lg font-semibold">Tools</summary>
            <MarkdownText text={context.tools} className="mt-2" />
          </details>
        )}
      </div>

      {panelOpen && (
        <ResizablePanel
          kind="context"
          id={ENTRIES_ID}
          defaultClassName="w-[28rem] min-w-[28rem]"
          minWidth={448}
          className={PANEL}
        >
          <h2 className="font-display text-lg font-semibold">Entries</h2>
          {context.entries.length === 0 ? (
            <p className="mt-2 text-muted">No entry yet.</p>
          ) : (
            <>
              <div className="mt-2 flex flex-wrap items-center gap-3 text-sm">
                <label className="flex items-center gap-2">
                  Kind
                  <select
                    value={filters.kind ?? ''}
                    onChange={(event) =>
                      setFilters({ ...filters, kind: event.target.value === '' ? null : event.target.value })
                    }
                    className="rounded border border-border bg-surface px-2 py-1"
                  >
                    <option value="">All</option>
                    {kinds.map((kind) => (
                      <option key={kind} value={kind}>
                        {kind}
                      </option>
                    ))}
                  </select>
                </label>
                <input
                  type="search"
                  aria-label="Search entries"
                  placeholder="Search title and body"
                  value={filters.search}
                  onChange={(event) => setFilters({ ...filters, search: event.target.value })}
                  className="rounded border border-border bg-surface px-2 py-1"
                />
              </div>
              {areas.length > 0 && (
                <div className="mt-2 flex flex-wrap items-center gap-2 text-sm" role="group" aria-label="Areas">
                  <span>Areas</span>
                  {areas.map((area) => (
                    <button
                      key={area}
                      type="button"
                      aria-pressed={filters.areas.includes(area)}
                      onClick={() => toggleArea(area)}
                      className={`rounded border px-2 py-0.5 ${
                        filters.areas.includes(area)
                          ? 'border-accent-from bg-surface-2 text-text'
                          : 'border-border text-muted hover:text-text'
                      }`}
                    >
                      {area}
                    </button>
                  ))}
                </div>
              )}
              {filters.file !== null && (
                <div className="mt-2 flex flex-wrap items-center gap-2 text-sm">
                  <span className="inline-flex items-center gap-1 rounded border border-accent-from bg-surface-2 px-2 py-0.5">
                    Entry: {filteredEntry?.title ?? filters.file}
                    <button
                      type="button"
                      aria-label="Clear the entry filter"
                      onClick={() => setFilters({ ...filters, file: null })}
                      className="text-muted hover:text-text"
                    >
                      ×
                    </button>
                  </span>
                </div>
              )}
              {shown.length === 0 ? (
                <p className="mt-4 text-muted">No entry matches these filters.</p>
              ) : (
                <ul className="mt-4 divide-y divide-border rounded border border-border">
                  {shown.map((entry) => (
                    <li key={entry.file_name} className="p-3">
                      <button
                        type="button"
                        aria-expanded={openFile === entry.file_name}
                        onClick={() => setOpenFile(openFile === entry.file_name ? null : entry.file_name)}
                        className="flex w-full flex-wrap items-baseline gap-x-3 gap-y-1 text-left"
                      >
                        <span className="text-sm text-muted">{entry.date ?? '?'}</span>
                        {entry.kind !== null && (
                          <span className="rounded bg-surface-2 px-1.5 text-xs">{entry.kind}</span>
                        )}
                        <span className="font-medium">{entry.title}</span>
                        {entry.areas.length > 0 && (
                          <span className="text-xs text-muted">{entry.areas.join(', ')}</span>
                        )}
                        {!entry.front_matter && (
                          <span className="rounded border border-border px-1.5 text-xs text-muted">
                            no front matter
                          </span>
                        )}
                        {entry.too_large && (
                          <span className="rounded border border-border px-1.5 text-xs text-muted">
                            too large
                          </span>
                        )}
                      </button>
                      {openFile === entry.file_name &&
                        (entry.too_large ? (
                          <p className="mt-2 text-sm text-muted">
                            This file is too large: it was not read.
                          </p>
                        ) : (
                          <MarkdownText text={entry.body} className="mt-3" />
                        ))}
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}
        </ResizablePanel>
      )}
    </section>
  )
}
