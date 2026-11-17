import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import type { StepDiff } from '../bindings/StepDiff'
import { DIRECTORY_DIFF_KEY_ROOT, sessionKeys, workflowKeys } from '../lib/api'
import type { TerminalPanelTab } from '../lib/terminalPanelTab'
import { directoryDiff, fieldValue, fileDiff, stepDiff, twoAgentDetail } from '../test-data'
import { TerminalSessionPanel } from './TerminalSessionPanel'

/** The keys, under `root`, of the queries the render built: a view that
 * is mounted builds its query, one that is not leaves none. */
function keysUnder(client: QueryClient, root: string): readonly unknown[][] {
  return client
    .getQueryCache()
    .getAll()
    .map((query) => [...query.queryKey])
    .filter((key) => key[0] === root)
}

function renderPanel(
  detail: SessionDetail | null,
  {
    sessionId = 's1',
    running = false,
    tab = 'usage',
    diff,
    step = null,
    workflow = null,
    unitDiff,
    client = new QueryClient(),
  }: {
    sessionId?: string | null
    running?: boolean
    tab?: TerminalPanelTab
    diff?: DirectoryDiff | null
    client?: QueryClient
    step?: string | null
    workflow?: SessionWorkflow | null
    unitDiff?: StepDiff
  } = {},
) {
  if (workflow !== null && unitDiff !== undefined) {
    client.setQueryData(workflowKeys.diff(workflow.id, workflow.step_id, workflow.item_id), {
      found: true,
      diff: unitDiff,
    })
  }
  client.setQueryData(
    sessionKeys.detail('omp', 's1'),
    detail === null ? { found: false } : { found: true, detail },
  )
  if (diff !== undefined) {
    client.setQueryData(
      sessionKeys.diff('omp', 's1', 'branch'),
      diff === null ? { found: false } : { found: true, diff },
    )
  }
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <TerminalSessionPanel
        source="omp"
        sessionId={sessionId}
        running={running}
        tab={tab}
        onSelectTab={() => {}}
        step={step === null ? null : <p>{step}</p>}
        terminalId="t1"
        workflow={workflow}
      />
    </QueryClientProvider>,
  )
}

describe('TerminalSessionPanel', () => {
  it('has the tabs Usage then Diff, Usage selected by default', () => {
    const markup = renderPanel(twoAgentDetail())

    expect([...markup.matchAll(/role="tab" aria-selected="(\w+)"[^>]*>([^<]+)</g)].map((m) => m.slice(1))).toEqual([
      ['true', 'Usage'],
      ['false', 'Diff'],
    ])
  })

  describe('Step tab', () => {
    it('comes first on a step Terminal, with Usage and Diff after it', () => {
      const markup = renderPanel(twoAgentDetail(), { tab: 'step', step: 'Step done here' })

      expect([...markup.matchAll(/role="tab" aria-selected="(\w+)"[^>]*>([^<]+)</g)].map((m) => m.slice(1))).toEqual([
        ['true', 'Step'],
        ['false', 'Usage'],
        ['false', 'Diff'],
      ])
      expect(markup).toContain('Step done here')
      expect(markup).not.toContain('Input tokens')
    })

    it('takes no room in the Usage and Diff tabs', () => {
      expect(renderPanel(twoAgentDetail(), { tab: 'usage', step: 'Step done here' })).not.toContain('Step done here')
      expect(renderPanel(twoAgentDetail(), { tab: 'diff', step: 'Step done here' })).not.toContain('Step done here')
    })
  })

  describe('Usage tab', () => {
    it('sums every agent of the session, subagents included', () => {
      const markup = renderPanel(twoAgentDetail())

      expect(fieldValue(markup, 'Cost')).toBe('~$0.5000')
      expect(fieldValue(markup, 'Input tokens')).toBe('1.5k')
      expect(fieldValue(markup, 'Output tokens')).toBe('300')
      expect(fieldValue(markup, 'Cache read tokens')).toBe('4.0k')
      expect(fieldValue(markup, 'Cache write tokens')).toBe('50')
      expect(fieldValue(markup, 'LLM calls')).toBe('5')
      expect(fieldValue(markup, 'Agents')).toBe('2')
    })

    it('counts the elapsed time from the first start to the last end once the Terminal exited', () => {
      expect(fieldValue(renderPanel(twoAgentDetail()), 'Elapsed')).toBe('7m30s')
    })

    it('counts the elapsed time up to now while the Terminal runs', () => {
      // The session started in 2026-01-01: far more than an hour ago.
      expect(fieldValue(renderPanel(twoAgentDetail(), { running: true }), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
    })

    it("shows the main agent's Context window gauge under Agents", () => {
      const detail = twoAgentDetail()
      detail.session.agents[0].context = { tokens: 40_000, model: 'demo-model', provider: null }
      detail.agent_context_windows = { main: 200_000 }

      const markup = renderPanel(detail)

      const gauge = markup.indexOf('>Context window<')
      expect(gauge).toBeGreaterThan(markup.indexOf('>Agents<'))
      expect(markup.slice(gauge)).toContain('<span class="font-display text-success">20%</span> 40.0k/200.0k')
    })

    it('shows no gauge for a main agent without a Context size', () => {
      expect(renderPanel(twoAgentDetail())).not.toContain('Context window')
    })

    it('shows no stale gauge once a refresh of the session fails', () => {
      const detail = twoAgentDetail()
      detail.session.agents[0].context = { tokens: 40_000, model: 'demo-model', provider: null }
      const client = new QueryClient()
      client.setQueryData(sessionKeys.detail('omp', 's1'), { found: true, detail })
      client
        .getQueryCache()
        .find({ queryKey: sessionKeys.detail('omp', 's1') })
        ?.setState({ status: 'error', error: new Error('boom') })

      const markup = renderToStaticMarkup(
        <QueryClientProvider client={client}>
          <TerminalSessionPanel
            source="omp"
            sessionId="s1"
            running={false}
            tab="usage"
            onSelectTab={() => {}}
            step={null}
            terminalId="t1"
            workflow={null}
          />
        </QueryClientProvider>,
      )

      expect(markup).toContain('Could not load the session')
      expect(markup).not.toContain('Context window')
    })

    it('waits for a session the Terminal has not named or the Archive does not hold yet', () => {
      expect(renderPanel(twoAgentDetail(), { sessionId: null })).toContain('Waiting for session')
      expect(renderPanel(null)).toContain('Waiting for session')
    })

    it('shows nothing of the diff, even with one loaded', () => {
      const files = [fileDiff({ path: 'src/main.rs' })]

      expect(renderPanel(twoAgentDetail(), { diff: directoryDiff({}, files) })).not.toContain('src/main.rs')
    })
  })

  describe('Diff tab', () => {
    it("shows the Directory diff of the Terminal's current session, with its switch and Refresh", () => {
      const files = [fileDiff({ path: 'src/main.rs', patch: '@@ -1 +1 @@\n-old\n+<b>new</b>\n' })]
      const markup = renderPanel(twoAgentDetail(), {
        tab: 'diff',
        diff: directoryDiff({ directory: '/work/app' }, files),
      })

      expect(/role="tab" aria-selected="true"[^>]*>([^<]+)</.exec(markup)?.[1]).toBe('Diff')
      expect(markup).toContain('/work/app')
      expect(markup).toContain('src/main.rs')
      expect(markup).toContain('&lt;b&gt;new&lt;/b&gt;')
      expect(markup).toContain('>Uncommitted<')
      expect(markup).toContain('>Refresh<')
      expect(markup).not.toContain('Input tokens')
    })

    it('waits for a session the Terminal has not named yet, reading nothing', () => {
      const client = new QueryClient()
      const markup = renderPanel(twoAgentDetail(), { sessionId: null, tab: 'diff', client })

      expect(markup).toContain('Waiting for session')
      expect(client.getQueryCache().findAll({ queryKey: sessionKeys.diffs('omp', 's1') })).toEqual([])
    })

    it('says the diff comes once the session is indexed while the Archive does not hold it', () => {
      const markup = renderPanel(null, { tab: 'diff', diff: null })

      expect(markup).toContain('The diff shows once the session is indexed.')
      expect(markup).not.toContain('no longer exists')
    })

    it('has no Step button on a Terminal with no step link, and never asks for a Step diff', () => {
      const client = new QueryClient()
      const markup = renderPanel(twoAgentDetail(), {
        tab: 'diff',
        diff: directoryDiff({ available_bases: ['branch', 'head'] }),
        client,
      })

      expect(markup).not.toContain('>Step<')
      expect(markup).toContain('>Branch<')
      expect(markup).toContain('>Uncommitted<')
      expect(keysUnder(client, 'workflows')).toEqual([])
    })
  })

  describe('Diff tab of a Step terminal', () => {
    const stepLink: SessionWorkflow = { id: 5, name: 'spec', step_id: 'implement', item_id: null }
    const itemLink: SessionWorkflow = { ...stepLink, item_id: 'a/b' }
    const overlap = { step_id: 'review', item_id: null }

    it("opens on Step, the unit's Step diff: Live, its summary and its overlap warning", () => {
      const markup = renderPanel(twoAgentDetail(), {
        tab: 'diff',
        workflow: stepLink,
        unitDiff: stepDiff({ overlaps: [overlap] }, [fileDiff({ path: 'src/step.rs' })]),
      })

      expect(markup).toContain('>Live<')
      expect(markup).toContain('1 file, +1 −1')
      expect(markup).toContain('src/step.rs')
      expect(markup).toContain('Step &quot;review&quot; also worked in this directory')
      expect(markup).toContain('>Refresh<')
      expect(/aria-pressed="true"[^>]*>([^<]+)</.exec(markup)?.[1]).toBe('Step')
      expect(markup).toContain('>Branch<')
      expect(markup).toContain('>Uncommitted<')
    })

    it('shows the Step diff while the Terminal names no session yet', () => {
      const markup = renderPanel(twoAgentDetail(), {
        sessionId: null,
        tab: 'diff',
        workflow: stepLink,
        unitDiff: stepDiff({}, [fileDiff({ path: 'src/step.rs' })]),
      })

      expect(markup).toContain('src/step.rs')
      expect(markup).not.toContain('Waiting for session')
    })

    it("asks for the step's route, the item's for an item, and nothing else", () => {
      const forStep = new QueryClient()
      renderPanel(twoAgentDetail(), { tab: 'diff', workflow: stepLink, client: forStep })
      const forItem = new QueryClient()
      renderPanel(twoAgentDetail(), { tab: 'diff', workflow: itemLink, client: forItem })

      expect(keysUnder(forStep, 'workflows')).toEqual([workflowKeys.diff(5, 'implement', null)])
      expect(keysUnder(forStep, DIRECTORY_DIFF_KEY_ROOT)).toEqual([])
      expect(keysUnder(forItem, 'workflows')).toEqual([workflowKeys.diff(5, 'implement', 'a/b')])
    })

    it('asks for nothing while another tab is displayed', () => {
      const client = new QueryClient()
      renderPanel(twoAgentDetail(), { tab: 'usage', workflow: stepLink, client })

      expect(keysUnder(client, 'workflows')).toEqual([])
    })
  })
})
