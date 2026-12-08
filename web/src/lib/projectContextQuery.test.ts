import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ProjectContext } from '../bindings/ProjectContext'
import { projectContextQuery } from './api'
import { invalidateForEvent, type LiveEvent } from './live'

const workflowChange = (project_id: number): LiveEvent => ({
  type: 'workflow-change',
  change: { workflow_id: 5, project_id },
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('the Project context query', () => {
  it('refetches on a workflow-change of the open project, not of another', async () => {
    const urls: string[] = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string) => {
        urls.push(url)
        return new Response(
          JSON.stringify({
            installed: true,
            state: null,
            tools: null,
            entries: [],
            freshness: { generated: null, workflows_done_since: null },
          } satisfies ProjectContext),
        )
      }),
    )
    const queryClient = new QueryClient()
    const observer = new QueryObserver(queryClient, projectContextQuery(12))
    const unsubscribe = observer.subscribe(() => {})
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    expect(urls).toEqual(['/api/projects/12/context'])

    invalidateForEvent(queryClient, workflowChange(13), null, '12')
    await Promise.resolve()
    expect(urls).toHaveLength(1)

    invalidateForEvent(queryClient, workflowChange(12), null, '12')
    await vi.waitFor(() => expect(urls).toHaveLength(2))
    unsubscribe()
  })
})
