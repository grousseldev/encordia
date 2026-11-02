// The frame of every page (spec #63): a small header linking the Home, the
// project list and the flat session list, above the routed page, which
// scrolls on its own. To their right, a "Subscriptions" button (milestone 4c,
// spec #353) opens a modal, on every page. After a `401` the routed page gives
// way to "Not authorized".

import { useState } from 'react'
import { Link, Outlet, useLocation } from 'react-router'
import { SubscriptionsControl } from '../components/SubscriptionsControl'
import { useUnauthorized } from '../lib/auth'
import { NotAuthorizedPage } from './NotAuthorizedPage'

export function Layout() {
  const { pathname } = useLocation()
  const unauthorized = useUnauthorized()
  const [subscriptionsOpen, setSubscriptionsOpen] = useState(false)
  const inHome = pathname === '/'
  const inProjects = pathname === '/projects' || pathname.startsWith('/projects/')
  const inSessions = pathname === '/sessions' || pathname.startsWith('/sessions/')

  function linkClass(active: boolean) {
    return `text-sm ${active ? 'font-semibold underline' : 'text-neutral-600 hover:underline'}`
  }

  return (
    <div className="flex h-screen flex-col">
      <nav className="flex shrink-0 items-center gap-4 border-b border-neutral-200 px-4 py-2">
        <span className="text-sm font-semibold">vibetrace</span>
        <Link to="/" className={linkClass(inHome)}>
          Home
        </Link>
        <Link to="/projects" className={linkClass(inProjects)}>
          Projects
        </Link>
        <Link to="/sessions" className={linkClass(inSessions)}>
          Sessions
        </Link>
        <SubscriptionsControl
          open={subscriptionsOpen}
          onOpen={() => setSubscriptionsOpen(true)}
          onClose={() => setSubscriptionsOpen(false)}
        />
      </nav>
      <div className="min-h-0 flex-1 overflow-auto">
        {unauthorized ? <NotAuthorizedPage /> : <Outlet />}
      </div>
    </div>
  )
}
