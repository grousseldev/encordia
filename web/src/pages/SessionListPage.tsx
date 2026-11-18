// The `/sessions` route: every archived session across projects, most
// recently started first (the API's own order), one row per session
// (spec #46), with the session's project in a column (spec #63).

import { useQuery } from '@tanstack/react-query'
import { EmptyState } from '../components/EmptyState'
import { SessionTable } from '../components/SessionTable'
import { fetchSessions, sessionKeys } from '../lib/api'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function SessionListPage() {
  useDocumentTitle(['Sessions'])
  const { data, isPending, isError } = useQuery({
    queryKey: sessionKeys.list(),
    queryFn: fetchSessions,
  })

  return (
    <main className="mx-auto max-w-5xl p-8">
      <h1 className="font-display text-2xl font-semibold">Sessions</h1>
      <p className="mt-2 text-muted">
        Every archived session across projects, most recently started first.
      </p>

      {isPending && <p className="mt-6 text-muted">Loading sessions…</p>}

      {isError && (
        <p className="mt-6 text-error">Could not load the session list. Retrying…</p>
      )}

      {data && data.length === 0 && (
        <EmptyState className="mt-6">
          No session yet. Run a coding agent: its sessions show up here as serve indexes them.
        </EmptyState>
      )}

      {data && data.length > 0 && <SessionTable rows={data} showProject />}
    </main>
  )
}
