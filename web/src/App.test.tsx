import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { StaticRouter } from 'react-router'
import { afterEach, describe, expect, it } from 'vitest'
import App from './App'
import type { SessionDetail } from './bindings/SessionDetail'
import { sessionKeys } from './lib/api'
import { markUnauthorized, resetUnauthorized } from './lib/auth'

function render(location: string, queryClient = new QueryClient()) {
  return renderToStaticMarkup(
    <QueryClientProvider client={queryClient}>
      <StaticRouter location={location}>
        <App />
      </StaticRouter>
    </QueryClientProvider>,
  )
}

function sessionDetail(
  project: SessionDetail['project'],
  extra: Partial<Pick<SessionDetail, 'launched' | 'name' | 'workflow'>> = {},
): SessionDetail {
  return {
    session: { id: 's1', source: 'oh-my-pi', cwd: '/Users/demo/code/my-app', agents: [], issues: [] },
    project,
    launched: false,
    name: null,
    workflow: null,
    deliverable: null,
    ...extra,
    agent_costs: {},
    agent_context_windows: {},
    agent_stats: {},
    total_cost: { kind: 'recorded', usd: 0, unknown_calls: 0 },
  }
}

afterEach(resetUnauthorized)

describe('App routes', () => {
  it.each([
    ['/', 'Loading projects'],
    ['/projects/12', 'Loading project'],
    ['/projects/none', 'Loading project'],
    ['/sessions', 'Loading sessions'],
    ['/sessions/omp/s1', 'Loading session'],
    ['/nowhere', 'Page not found'],
  ])('%s shows its own page', (location, marker) => {
    expect(render(location)).toContain(marker)
  })

  it.each(['/', '/projects/12', '/sessions', '/sessions/omp/s1', '/nowhere'])(
    '%s has the Projects and Sessions links',
    (location) => {
      const markup = render(location)

      expect(markup).toContain('href="/"')
      expect(markup).toContain('href="/sessions"')
    },
  )
})

describe('App after a 401', () => {
  it('replaces the page with the Not authorized screen naming the link serve prints', () => {
    markUnauthorized()

    const markup = render('/')

    expect(markup).toContain('Not authorized')
    expect(markup).toContain('vibetrace serve')
    expect(markup).toContain('token rotate')
    expect(markup).not.toContain('Loading projects')
  })

  it('does so on every route, the navigation staying', () => {
    markUnauthorized()

    for (const location of ['/projects/12', '/sessions', '/sessions/omp/s1']) {
      const markup = render(location)

      expect(markup).toContain('Not authorized')
      expect(markup).toContain('href="/sessions"')
    }
  })
})

describe('the session page', () => {
  function renderSession(
    project: SessionDetail['project'],
    launch?: Partial<Pick<SessionDetail, 'launched' | 'name' | 'workflow'>>,
  ) {
    const queryClient = new QueryClient()
    queryClient.setQueryData(sessionKeys.detail('omp', 's1'), {
      found: true,
      detail: sessionDetail(project, launch),
    })
    return render('/sessions/omp/s1', queryClient)
  }

  it("links back to the session's project page, named after the project", () => {
    const markup = renderSession({ id: 12, root: '/Users/demo/code/my-app', worktree: null })

    expect(markup).toContain('href="/projects/12"')
    expect(markup).toContain('← my-app')
  })

  it('links back to "No project" for a session without one', () => {
    const markup = renderSession(null)

    expect(markup).toContain('href="/projects/none"')
    expect(markup).toContain('← No project')
  })

  it('shows the launched badge and the Session name in the header of a launched session', () => {
    const markup = renderSession(null, { launched: true, name: 'refactor auth' })

    expect(markup).toContain('launched')
    expect(markup).toContain('refactor auth')
  })

  it('shows the launched badge with no name for a session launched unnamed', () => {
    const markup = renderSession(null, { launched: true, name: null })

    expect(markup).toContain('launched')
  })

  it('shows neither the badge nor a name for a session only found on disk', () => {
    const markup = renderSession(null)

    expect(markup).not.toContain('launched')
  })

  it("links a step's session to its Workflow in the header", () => {
    const markup = renderSession(null, {
      workflow: { id: 7, name: 'Release run', step_id: 'implement', item_id: null },
    })

    expect(markup).toContain('Workflow Release run · step implement')
    expect(markup).toContain('href="/workflows/7"')
  })

  it('shows no Workflow link for a session no step ran', () => {
    expect(renderSession(null)).not.toContain('Workflow')
  })
})
