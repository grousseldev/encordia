// The `/sessions` route: every archived session across projects, most
// recently started first (the API's own order), one row per session
// (spec #46), with the session's project in a column (spec #63).

import { useQuery } from '@tanstack/react-query'
import { SessionTable } from '../components/SessionTable'
import { fetchSessions, sessionKeys } from '../lib/api'

export function SessionListPage() {
  const { data, isPending, isError } = useQuery({
    queryKey: sessionKeys.list(),
    queryFn: fetchSessions,
  })

  return (
    <main className="mx-auto max-w-5xl p-8">
      <h1 className="text-2xl font-semibold">Sessions</h1>
      <p className="mt-2 text-neutral-500">
        Every archived session across projects, most recently started first.
      </p>

      {isPending && <p className="mt-6 text-neutral-500">Loading sessions…</p>}

      {isError && (
        <p className="mt-6 text-red-600">Could not load the session list. Retrying…</p>
      )}

      {data && data.length === 0 && (
        <p className="mt-6 text-neutral-500">
          No session yet. Run a coding agent: its sessions show up here as serve indexes them.
        </p>
      )}

      {data && data.length > 0 && <SessionTable rows={data} showProject />}
    </main>
  )
}
