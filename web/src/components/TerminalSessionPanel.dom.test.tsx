// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import { DIRECTORY_DIFF_KEY_ROOT, sessionKeys, workflowKeys } from '../lib/api'
import { directoryDiff, fileDiff, stepDiff, twoAgentDetail } from '../test-data'
import { TerminalSessionPanel } from './TerminalSessionPanel'

const stepLink: SessionWorkflow = { id: 5, name: 'spec', step_id: 'implement', item_id: null }

/** A client holding every diff the switch can show, never refetched: the
 * views read the cache only. */
function seededClient(): QueryClient {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  })
  client.setQueryData(sessionKeys.detail('omp', 's1'), { found: true, detail: twoAgentDetail() })
  client.setQueryData(workflowKeys.diff(5, 'implement', null), {
    found: true,
    diff: stepDiff({}, [fileDiff({ path: 'src/step.rs' })]),
  })
  client.setQueryData(sessionKeys.diff('omp', 's1', 'branch'), {
    found: true,
    diff: directoryDiff({ available_bases: ['branch', 'head'] }, [fileDiff({ path: 'on-branch.rs' })]),
  })
  client.setQueryData(sessionKeys.diff('omp', 's1', 'head'), {
    found: true,
    diff: directoryDiff({ available_bases: ['branch', 'head'] }, [fileDiff({ path: 'uncommitted.rs' })]),
  })
  return client
}

/** The Directory diff queries an observer is mounted for: the view on screen. */
function observedDirectoryDiffs(client: QueryClient): readonly unknown[][] {
  return client
    .getQueryCache()
    .getAll()
    .filter((query) => query.queryKey[0] === DIRECTORY_DIFF_KEY_ROOT && query.getObserversCount() > 0)
    .map((query) => [...query.queryKey])
}

function pressed(): string[] {
  return screen
    .getAllByRole('button', { pressed: true })
    .map((button) => button.textContent ?? '')
}

afterEach(cleanup)

describe('TerminalSessionPanel, the switch of a Step terminal', () => {
  it('goes from Step to Branch, then to Uncommitted, asking for the chosen base only', () => {
    const client = seededClient()
    render(
      <QueryClientProvider client={client}>
        <TerminalSessionPanel
          source="omp"
          sessionId="s1"
          running
          tab="diff"
          onSelectTab={() => {}}
          step={null}
          terminalId="t1"
          workflow={stepLink}
        />
      </QueryClientProvider>,
    )
    expect(pressed()).toEqual(['Step'])
    expect(screen.getByText('src/step.rs')).toBeTruthy()
    expect(observedDirectoryDiffs(client)).toEqual([])

    fireEvent.click(screen.getByRole('button', { name: 'Branch' }))

    expect(pressed()).toEqual(['Branch'])
    expect(screen.getByText('on-branch.rs')).toBeTruthy()
    expect(screen.queryByText('src/step.rs')).toBeNull()
    expect(observedDirectoryDiffs(client)).toEqual([sessionKeys.diff('omp', 's1', 'branch')])
    expect(screen.getAllByRole('button', { name: 'Uncommitted' })).toHaveLength(1)

    fireEvent.click(screen.getByRole('button', { name: 'Uncommitted' }))

    expect(pressed()).toEqual(['Uncommitted'])
    expect(screen.getByText('uncommitted.rs')).toBeTruthy()
    expect(observedDirectoryDiffs(client)).toEqual([sessionKeys.diff('omp', 's1', 'head')])
    expect(screen.getAllByRole('button', { name: 'Branch' })).toHaveLength(1)
  })
})
