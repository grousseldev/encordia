import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import { sessionKeys } from '../lib/api'
import type { SessionPanelTab } from '../lib/sessionPanelTab'
import { directoryDiff, fileDiff, sessionDetail } from '../test-data'
import { SessionGraphView } from './SessionGraphView'

describe('SessionGraphView', () => {
  function renderView(detailOpen: boolean, tab?: SessionPanelTab, diff?: DirectoryDiff) {
    const client = new QueryClient()
    client.setQueryData(sessionKeys.detail('omp', 's1'), { found: true, detail: sessionDetail() })
    if (diff !== undefined) client.setQueryData(sessionKeys.diff('omp', 's1', 'branch'), { found: true, diff })
    return renderToStaticMarkup(
      <QueryClientProvider client={client}>
        <SessionGraphView
          source="omp"
          sessionId="s1"
          selectedAgentId={null}
          onSelectAgent={() => {}}
          detailOpen={detailOpen}
          tab={tab}
          onSelectTab={() => {}}
        />
      </QueryClientProvider>,
    )
  }

  it('keeps the detail panel collapsed when asked to', () => {
    expect(renderView(false)).not.toContain('Working directory')
  })

  it('shows the detail panel (session summary) when open', () => {
    expect(renderView(true)).toContain('Working directory')
  })

  describe('Diff tab', () => {
    const files = [fileDiff({ path: 'src/main.rs', patch: '@@ -1 +1 @@\n-old\n+<b>new</b>\n' })]

    it('is in the tab bar after Details, and Details is selected by default', () => {
      const markup = renderView(true)

      expect([...markup.matchAll(/role="tab" aria-selected="(\w+)"[^>]*>([^<]+)</g)].map((m) => m.slice(1))).toEqual([
        ['true', 'Details'],
        ['false', 'Diff'],
      ])
    })

    it('shows nothing of the diff while another tab is open, even with one loaded', () => {
      const markup = renderView(true, 'details', directoryDiff({}, files))

      expect(markup).not.toContain('src/main.rs')
      expect(markup).toContain('Working directory')
    })

    it('shows the directory, the base and that the changes are the directory’s now', () => {
      const markup = renderView(true, 'diff', directoryDiff({ directory: '/work/app' }, files))

      expect(/role="tab" aria-selected="true"[^>]*>([^<]+)</.exec(markup)?.[1]).toBe('Diff')
      expect(markup).toContain('/work/app')
      expect(markup).toContain('HEAD')
      expect(markup).toContain('0123456')
      expect(markup).toContain('the changes of this directory now, not only this session')
      expect(markup).not.toContain('Working directory')
    })

    it('shows the files with the Step diff’s rendering, the patch as text', () => {
      const markup = renderView(true, 'diff', directoryDiff({}, files))

      expect(markup).toContain('1 file, +1 −1')
      expect(markup).toContain('src/main.rs')
      expect(markup).toContain('&lt;b&gt;new&lt;/b&gt;')
      expect(markup).not.toContain('<b>new</b>')
    })

    it('names the base ref for the Branch base, and says when there are no changes', () => {
      const base = { kind: 'branch', ref: 'origin/main', commit: 'abcdef0123456789' } as const
      const markup = renderView(true, 'diff', directoryDiff({ base }, []))

      expect(markup).toContain('origin/main')
      expect(markup).toContain('abcdef0')
      expect(markup).toContain('No changes against origin/main (abcdef0)')
    })

    it('names the Uncommitted base when it has no changes', () => {
      const markup = renderView(true, 'diff', directoryDiff({}, []))

      expect(markup).toContain('No changes against HEAD (0123456)')
    })

    /** The (pressed, label) of each button of the base switch. */
    function switchButtons(markup: string) {
      return [...markup.matchAll(/<button[^>]*aria-pressed="(\w+)"[^>]*>([^<]+)</g)].map((m) =>
        m.slice(1),
      )
    }

    it('offers both bases when Branch is available, Branch being the one chosen', () => {
      const base = { kind: 'branch', ref: 'origin/main', commit: 'abcdef0123456789' } as const
      const both = directoryDiff(
        { base, available_bases: ['branch', 'head'], branch_unavailable: null },
        files,
      )

      const markup = renderView(true, 'diff', both)

      expect(switchButtons(markup)).toEqual([
        ['true', 'Branch'],
        ['false', 'Uncommitted'],
      ])
      expect(markup).not.toContain('not offered')
    })

    it('offers only Uncommitted, with the reason Branch is not, when there is no Default branch', () => {
      const only = directoryDiff(
        { available_bases: ['head'], branch_unavailable: 'the repository has no Default branch' },
        files,
      )

      const markup = renderView(true, 'diff', only)

      expect(switchButtons(markup)).toEqual([['true', 'Uncommitted']])
      expect(markup).toContain('the repository has no Default branch')
    })

    it('has a Refresh button, also when there is no diff', () => {
      expect(renderView(true, 'diff', directoryDiff({}, files))).toContain('>Refresh<')
      const none = directoryDiff(
        { base: null, available_bases: [], branch_unavailable: null, reason: 'x' },
        [],
      )
      expect(renderView(true, 'diff', none)).toContain('>Refresh<')
    })

    it('shows the reason when no diff can be produced, without an error state', () => {
      const none = directoryDiff(
        { base: null, available_bases: [], branch_unavailable: null, reason: 'not a git working tree' },
        [],
      )

      const markup = renderView(true, 'diff', none)

      expect(markup).toContain('not a git working tree')
      expect(markup).not.toContain('Could not load')
      expect(markup).not.toContain('No changes')
      expect(markup).not.toContain('1 file')
    })

    it('says so while loading', () => {
      expect(renderView(true, 'diff')).toContain('Loading the diff')
    })
  })
})
