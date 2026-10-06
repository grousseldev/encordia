// The frame of every page (spec #63): a small header linking the project
// list and the flat session list, with the local repository's branch and
// sync status, above the routed page, which scrolls on
// its own. After a `401` the routed page gives way to "Not authorized".

import { useQuery } from '@tanstack/react-query'
import { Link, Outlet, useLocation } from 'react-router'
import { fetchRepoStatus, repoKeys } from '../lib/api'
import { repoSyncLabel } from '../lib/repo'
import { shouldRetry, useUnauthorized } from '../lib/auth'
import { NotAuthorizedPage } from './NotAuthorizedPage'

/** The branch the local repository is on, and where it stands. Git changes
 * send no SSE event, so it polls. Shows nothing until known or outside a
 * git repository. */
function RepoBadge() {
  const { data } = useQuery({
    queryKey: repoKeys.status(),
    queryFn: fetchRepoStatus,
    refetchInterval: 10_000,
    retry: shouldRetry,
  })
  if (!data) return null
  return (
    <span className="ml-auto text-sm text-neutral-600" title={data.upstream ?? undefined}>
      <span className="font-mono">{data.branch ?? '(detached HEAD)'}</span> · {repoSyncLabel(data)}
    </span>
  )
}

export function Layout() {
  const { pathname } = useLocation()
  const unauthorized = useUnauthorized()
  const inSessions = pathname === '/sessions' || pathname.startsWith('/sessions/')

  function linkClass(active: boolean) {
    return `text-sm ${active ? 'font-semibold underline' : 'text-neutral-600 hover:underline'}`
  }

  return (
    <div className="flex h-screen flex-col">
      <nav className="flex shrink-0 items-center gap-4 border-b border-neutral-200 px-4 py-2">
        <span className="text-sm font-semibold">vibetrace</span>
        <Link to="/" className={linkClass(!inSessions)}>
          Projects
        </Link>
        <Link to="/sessions" className={linkClass(inSessions)}>
          Sessions
        </Link>
        <RepoBadge />
      </nav>
      <div className="min-h-0 flex-1 overflow-auto">
        {unauthorized ? <NotAuthorizedPage /> : <Outlet />}
      </div>
    </div>
  )
}
