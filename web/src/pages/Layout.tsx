// The frame of every page (spec #63, restyled by spec #465): a left sidebar
// with the logo and "Encordia", then Home, Projects and Sessions (the active
// one tinted with the brand gradient), and at the bottom the Theme switch
// (milestone 11c, spec #479: three icons, or one cycling button when icons
// only), then the "Subscriptions" button (milestone 4c, spec #353) with the gauge of the most loaded limit,
// then the collapse toggle. The routed page scrolls on its own beside it.
// The sidebar is expanded or icons only: the user's choice is kept in
// `localStorage`, and from 800 to 1024 px wide it is icons only whatever the
// choice (`sidebarState`). After a `401` the routed page gives way to "Not
// authorized".

import { useQuery } from '@tanstack/react-query'
import { useEffect, useState, type ReactNode } from 'react'
import { Link, Outlet, useLocation } from 'react-router'
import { SubscriptionsControl } from '../components/SubscriptionsControl'
import { fetchSubscriptions, subscriptionKeys } from '../lib/api'
import { useUnauthorized } from '../lib/auth'
import { browserStorage } from '../lib/panelWidth'
import {
  effectiveSidebarState,
  readSidebarState,
  writeSidebarState,
  type SidebarState,
} from '../lib/sidebarState'
import { mostLoadedLimit } from '../lib/subscriptions'
import { nextThemeChoice, type ThemeChoice } from '../lib/themeState'
import { useTheme } from '../lib/useTheme'
import { NotAuthorizedPage } from './NotAuthorizedPage'

const ICON_CLASS = 'size-5 flex-none fill-none stroke-current stroke-[1.8]'

function Icon({ children }: { children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 24 24"
      aria-hidden="true"
      className={ICON_CLASS}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {children}
    </svg>
  )
}

const THEME_CHOICES: { choice: ThemeChoice; label: string; icon: ReactNode }[] = [
  {
    choice: 'system',
    label: 'System',
    icon: (
      <Icon>
        <rect x="3" y="4" width="18" height="12" rx="2" />
        <path d="M8 20h8M12 16v4" />
      </Icon>
    ),
  },
  {
    choice: 'light',
    label: 'Light',
    icon: (
      <Icon>
        <circle cx="12" cy="12" r="4" />
        <path d="M12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
      </Icon>
    ),
  },
  {
    choice: 'dark',
    label: 'Dark',
    icon: (
      <Icon>
        <path d="M20 14.5A8 8 0 0 1 9.5 4 8 8 0 1 0 20 14.5z" />
      </Icon>
    ),
  },
]

function ThemeSwitch({ collapsed }: { collapsed: boolean }) {
  const { choice, setChoice } = useTheme()
  if (collapsed) {
    const current = THEME_CHOICES.find((entry) => entry.choice === choice) ?? THEME_CHOICES[0]
    const label = `Theme: ${current.label}`
    return (
      <button
        type="button"
        title={label}
        aria-label={label}
        onClick={() => setChoice(nextThemeChoice(choice))}
        className="flex h-10 w-full items-center justify-center rounded-md border border-transparent px-2.5 text-muted hover:bg-surface-2 hover:text-text"
      >
        {current.icon}
      </button>
    )
  }
  return (
    <div role="group" aria-label="Theme" className="flex gap-1">
      {THEME_CHOICES.map((entry) => {
        const pressed = entry.choice === choice
        return (
          <button
            key={entry.choice}
            type="button"
            title={entry.label}
            aria-label={entry.label}
            aria-pressed={pressed}
            onClick={() => setChoice(entry.choice)}
            className={`flex h-10 flex-1 items-center justify-center rounded-md border ${
              pressed
                ? 'border-accent/35 bg-linear-to-r from-accent/20 to-accent-to/10 text-text'
                : 'border-transparent text-muted hover:bg-surface-2 hover:text-text'
            }`}
          >
            {entry.icon}
          </button>
        )
      })}
    </div>
  )
}

function viewportWidth(): number {
  return typeof window === 'undefined' ? Number.POSITIVE_INFINITY : window.innerWidth
}

export function Layout() {
  const { pathname } = useLocation()
  const unauthorized = useUnauthorized()
  const [subscriptionsOpen, setSubscriptionsOpen] = useState(false)
  const [stored, setStored] = useState<SidebarState>(() => readSidebarState(browserStorage()))
  const [width, setWidth] = useState(viewportWidth)
  // The same query as the Home's block and the modal: no new API call.
  const subscriptions = useQuery({
    queryKey: subscriptionKeys.list(),
    queryFn: () => fetchSubscriptions(),
  })
  useEffect(() => {
    const onResize = () => setWidth(viewportWidth())
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [])

  const state = effectiveSidebarState(stored, width)
  const collapsed = state === 'collapsed'
  const inHome = pathname === '/'
  const inProjects = pathname === '/projects' || pathname.startsWith('/projects/')
  const inSessions = pathname === '/sessions' || pathname.startsWith('/sessions/')
  const limit = subscriptions.data === undefined ? null : mostLoadedLimit(subscriptions.data)
  const toggleLabel = collapsed ? 'Expand the sidebar' : 'Collapse the sidebar'
  const iconsOnlyByWidth = effectiveSidebarState('expanded', width) === 'collapsed'

  function toggle() {
    const next: SidebarState = stored === 'collapsed' ? 'expanded' : 'collapsed'
    setStored(next)
    writeSidebarState(browserStorage(), next)
  }

  function itemClass(active: boolean) {
    return `flex h-10 items-center gap-3 rounded-md border px-2.5 font-medium ${collapsed ? 'justify-center' : ''} ${
      active
        ? 'border-accent/35 bg-linear-to-r from-accent/20 to-accent-to/10 text-text'
        : 'border-transparent text-muted hover:bg-surface-2 hover:text-text'
    }`
  }

  function item(to: string, label: string, active: boolean, icon: ReactNode) {
    return (
      <Link
        to={to}
        title={label}
        aria-label={collapsed ? label : undefined}
        aria-current={active ? 'page' : undefined}
        className={itemClass(active)}
      >
        {icon}
        {!collapsed && <span>{label}</span>}
      </Link>
    )
  }

  return (
    <div className="flex h-screen">
      <aside
        className={`flex shrink-0 flex-col gap-1 border-r border-border bg-surface px-3 py-4 ${collapsed ? 'w-16' : 'w-58'}`}
      >
        <Link
          to="/"
          title="Encordia"
          className={`flex items-center gap-2.5 px-2 pb-4 font-display text-xl font-bold ${collapsed ? 'justify-center px-0' : ''}`}
        >
          <img
            src="/encordia-logo-64.png"
            srcSet="/encordia-logo-256.png 2x"
            alt=""
            width={collapsed ? 40 : 48}
            height={collapsed ? 40 : 48}
            className="flex-none"
          />
          {!collapsed ? <span>Encordia</span> : <span className="sr-only">Encordia</span>}
        </Link>
        <nav className="flex flex-col gap-1">
          {item(
            '/',
            'Home',
            inHome,
            <Icon>
              <path d="M3 11l9-8 9 8" />
              <path d="M5 10v10h5v-6h4v6h5V10" />
            </Icon>,
          )}
          {item(
            '/projects',
            'Projects',
            inProjects,
            <Icon>
              <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
            </Icon>,
          )}
          {item(
            '/sessions',
            'Sessions',
            inSessions,
            <Icon>
              <rect x="3" y="4" width="18" height="16" rx="2" />
              <path d="M7 9l3 3-3 3M13 15h4" />
            </Icon>,
          )}
        </nav>
        <div className="mt-auto flex flex-col gap-1">
          <ThemeSwitch collapsed={collapsed} />
          <SubscriptionsControl
            open={subscriptionsOpen}
            onOpen={() => setSubscriptionsOpen(true)}
            onClose={() => setSubscriptionsOpen(false)}
            limit={limit}
            collapsed={collapsed}
          />
          {!iconsOnlyByWidth && (
            <button
              type="button"
              title={toggleLabel}
              aria-label={toggleLabel}
              onClick={toggle}
              className={`flex h-10 w-full items-center gap-3 rounded-md border border-transparent px-2.5 text-left font-medium text-muted hover:bg-surface-2 hover:text-text ${collapsed ? 'justify-center' : ''}`}
            >
              <svg
                viewBox="0 0 24 24"
                aria-hidden="true"
                className={`${ICON_CLASS} ${collapsed ? 'rotate-180' : ''}`}
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <path d="M15 6l-6 6 6 6" />
              </svg>
              {!collapsed && <span>Collapse</span>}
            </button>
          )}
        </div>
      </aside>
      <div className="min-h-0 min-w-0 flex-1 overflow-auto">
        {unauthorized ? <NotAuthorizedPage /> : <Outlet />}
      </div>
    </div>
  )
}
