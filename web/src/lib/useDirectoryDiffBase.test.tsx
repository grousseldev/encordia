import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'
import { directoryDiff } from '../test-data'
import { sessionKeys } from './api'
import { useDirectoryDiff } from './useDirectoryDiff'

/** Renders the hook against a cache that holds the session's diff for `cached`
 * only, so the base it asked for shows as `ready` (that base) or `loading`. */
function shown(cached: DirectoryDiffBase, heldBase?: DirectoryDiffBase): string {
  const client = new QueryClient()
  client.setQueryData(sessionKeys.diff('omp', 's1', cached), { found: true, diff: directoryDiff() })
  function Probe() {
    const diff = useDirectoryDiff('omp', 's1', true, heldBase)
    return <p>{diff.status === 'ready' ? `ready ${diff.base}` : diff.status}</p>
  }
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <Probe />
    </QueryClientProvider>,
  )
}

describe('useDirectoryDiff, the base', () => {
  it('asks for the base the caller gives', () => {
    expect(shown('head', 'head')).toBe('<p>ready head</p>')
    expect(shown('branch', 'head')).toBe('<p>loading</p>')
  })

  it('asks for Branch when the caller gives none', () => {
    expect(shown('branch')).toBe('<p>ready branch</p>')
    expect(shown('head')).toBe('<p>loading</p>')
  })
})
