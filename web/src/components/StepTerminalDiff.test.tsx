import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'
import { DIRECTORY_DIFF_KEY_ROOT, sessionKeys } from '../lib/api'
import type { TerminalDiffChoice } from '../lib/useTerminalDiffChoice'
import { directoryDiff, fileDiff } from '../test-data'
import { StepTerminalDiff } from './StepTerminalDiff'

const workflow = { id: 5, name: 'spec', step_id: 'implement', item_id: null }

function render(
  choice: TerminalDiffChoice,
  {
    sessionId = 's1',
    cached,
    client = new QueryClient(),
  }: {
    sessionId?: string | null
    cached?: { base: DirectoryDiffBase; diff: DirectoryDiff | null }
    client?: QueryClient
  } = {},
): string {
  if (cached !== undefined) {
    client.setQueryData(
      sessionKeys.diff('omp', 's1', cached.base),
      cached.diff === null ? { found: false } : { found: true, diff: cached.diff },
    )
  }
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <StepTerminalDiff
        source="omp"
        sessionId={sessionId}
        workflow={workflow}
        choice={choice}
        onChoose={() => {}}
      />
    </QueryClientProvider>,
  )
}

/** The labels of the pressed buttons. */
function pressed(markup: string): string[] {
  return [...markup.matchAll(/aria-pressed="true"[^>]*>([^<]+)</g)].map((match) => match[1])
}

const both: DirectoryDiffBase[] = ['branch', 'head']

describe('StepTerminalDiff, Branch and Uncommitted', () => {
  it('shows the Directory diff of the current session, its warning and Refresh, with one switch of three', () => {
    const markup = render('branch', {
      cached: {
        base: 'branch',
        diff: directoryDiff({ available_bases: both, directory: '/work/app' }, [
          fileDiff({ path: 'src/main.rs' }),
        ]),
      },
    })

    expect(pressed(markup)).toEqual(['Branch'])
    expect(markup).toContain('/work/app')
    expect(markup).toContain('src/main.rs')
    expect(markup).toContain('not only this session&#x27;s')
    expect(markup).toContain('>Refresh<')
    // The switch is the only one: its three buttons, each once.
    expect(markup.match(/>Step</g)).toHaveLength(1)
    expect(markup.match(/>Branch</g)).toHaveLength(1)
    expect(markup.match(/>Uncommitted</g)).toHaveLength(1)
  })

  it('asks for the route of the chosen base, and for no Step diff', () => {
    const forBranch = new QueryClient()
    render('branch', { client: forBranch })
    const forHead = new QueryClient()
    render('head', { client: forHead })

    expect(forBranch.getQueryCache().getAll().map((query) => query.queryKey)).toEqual([
      sessionKeys.diff('omp', 's1', 'branch'),
    ])
    expect(forHead.getQueryCache().getAll().map((query) => query.queryKey)).toEqual([
      sessionKeys.diff('omp', 's1', 'head'),
    ])
  })

  it('presses Uncommitted when it is chosen', () => {
    const markup = render('head', {
      cached: { base: 'head', diff: directoryDiff({ available_bases: both }) },
    })

    expect(pressed(markup)).toEqual(['Uncommitted'])
    expect(markup).toContain('Against HEAD (0123456)')
  })

  it('shows Uncommitted, chosen, with the reason when Branch is not offered', () => {
    const markup = render('branch', {
      cached: {
        base: 'branch',
        diff: directoryDiff({ available_bases: ['head'], branch_unavailable: 'no default branch here' }),
      },
    })

    expect(pressed(markup)).toEqual(['Uncommitted'])
    expect(markup).toContain('Branch is not offered: no default branch here')
    expect(markup).toContain('Against HEAD (0123456)')
  })

  it('keeps the switch and waits for a session the Terminal has not named yet, reading nothing', () => {
    const client = new QueryClient()
    const markup = render('head', { sessionId: null, client })

    expect(markup).toContain('Waiting for session')
    expect(pressed(markup)).toEqual(['Uncommitted'])
    expect(client.getQueryCache().getAll()).toEqual([])
  })

  it('says the diff comes once the session is indexed while the Archive does not hold it', () => {
    const markup = render('branch', { cached: { base: 'branch', diff: null } })

    expect(markup).toContain('The diff shows once the session is indexed.')
    expect(pressed(markup)).toEqual(['Branch'])
  })

  it('reads the Directory diff under its own key root only', () => {
    const client = new QueryClient()
    render('head', { client })

    expect(client.getQueryCache().getAll().every((query) => query.queryKey[0] === DIRECTORY_DIFF_KEY_ROOT)).toBe(
      true,
    )
  })
})
