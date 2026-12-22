// The project page's "Includes" section (milestone 15a, spec #651): one row
// per Include of `.encordia/includes.yaml`, with its alias, Shared repository,
// ref and the commit the Include cache holds, or "not fetched". The list is
// read from the cache only, so the page opens offline; the "Fetch includes"
// button is the one place that contacts the network (ADR 0066). A project
// without `includes.yaml` shows no section. The list and the request belong
// to the page around it (`ProjectPage`); `null` is a list not loaded yet.

import type { IncludesBody } from '../bindings/IncludesBody'
import { plural } from '../lib/format'
import { TemplateErrors } from './TemplateErrors'

export interface IncludesState {
  /** The Includes as read, `null` until they are. */
  body: IncludesBody | null
  /** Why the read failed, if it did. */
  error: string | null
  /** A "Fetch includes" is on its way. */
  fetching: boolean
  /** Why the last "Fetch includes" failed as a whole, if it did. */
  fetchError: string | null
  onFetch: () => void
}

export function ProjectIncludes({ body, error, fetching, fetchError, onFetch }: IncludesState) {
  if (error !== null) {
    return (
      <section className="mt-6">
        <h2 className="font-display text-lg font-semibold">Includes</h2>
        <p className="mt-2 text-sm text-error">{error}</p>
      </section>
    )
  }
  if (body === null || (body.includes.length === 0 && body.errors.length === 0)) return null
  return (
    <section className="mt-6">
      <div className="flex items-center justify-between gap-4">
        <h2 className="font-display text-lg font-semibold">Includes</h2>
        {body.includes.length > 0 && (
          <button
            type="button"
            disabled={fetching}
            onClick={onFetch}
            className="btn-secondary px-3 py-1 text-sm disabled:opacity-50"
          >
            {fetching ? 'Fetching…' : 'Fetch includes'}
          </button>
        )}
      </div>
      {fetchError !== null && <p className="mt-2 text-sm text-error">{fetchError}</p>}
      {body.errors.length > 0 && (
        <div className="mt-2">
          <p className="text-sm text-error">{`invalid · ${plural(body.errors.length, 'error')}`}</p>
          <TemplateErrors errors={body.errors} />
        </div>
      )}
      {body.includes.length > 0 && (
        <ul className="mt-2 grid grid-cols-[auto_minmax(0,1fr)_auto_auto] gap-x-4 text-sm">
          {body.includes.map((include) => (
            <li
              key={include.name}
              className="col-span-full grid grid-cols-subgrid items-baseline border-b border-border py-2"
            >
              <span className="whitespace-nowrap font-medium">{include.name}</span>
              <span className="truncate text-muted" title={include.repository}>
                {include.repository}
              </span>
              <span className="whitespace-nowrap font-mono text-muted">{include.ref}</span>
              {include.commit === null ? (
                <span className="whitespace-nowrap text-muted">not fetched</span>
              ) : (
                <span className="whitespace-nowrap font-mono">{include.commit.slice(0, 7)}</span>
              )}
              {include.error !== null && (
                <span className="col-span-full text-error">{include.error}</span>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
