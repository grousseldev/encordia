// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import { projectKeys } from '../lib/api'
import { repositoryStatus } from '../test-data'
import { ProjectRepository } from './ProjectRepository'

const ROOT = repositoryStatus({ name: 'my-app', path: '/code/my-app' })
const ALPHA = repositoryStatus({ name: 'alpha', path: '/code/my-app-alpha' })
const BETA = repositoryStatus({ name: 'beta', path: '/code/my-app-beta' })

/** Replaces `fetch` with a stub answering every call with `response`. */
function stubFetch(response: () => Response) {
  const stub = vi.fn(() => Promise.resolve(response()))
  vi.stubGlobal('fetch', stub)
  return stub
}

function renderRepository(statuses: RepositoryStatus[], client = new QueryClient()) {
  render(
    <QueryClientProvider client={client}>
      <ProjectRepository
        projectId={4}
        statuses={statuses}
        error={null}
        refreshing={false}
        onRefresh={() => {}}
      />
    </QueryClientProvider>,
  )
  return client
}

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('ProjectRepository, Remove worktree button', () => {
  it('has one button per worktree and none on the root', () => {
    renderRepository([ROOT, ALPHA, BETA])

    expect(screen.getAllByRole('button', { name: /^Remove worktree/ })).toHaveLength(2)
    const root = screen.getByText('my-app').closest('div.rounded')
    expect(root).not.toBeNull()
    expect(root?.querySelector('button')).toBeNull()
  })

  it('names the worktree in the accessible name of its button', () => {
    renderRepository([ROOT, ALPHA, BETA])

    expect(screen.getByRole('button', { name: 'Remove worktree alpha' })).toBeDefined()
    expect(screen.getByRole('button', { name: 'Remove worktree beta' })).toBeDefined()
  })

  it('also has the button on a worktree whose status is unavailable', () => {
    const gone = repositoryStatus({
      name: 'gone',
      path: '/code/my-app-gone',
      state: 'unavailable',
      reason: 'directory does not exist',
    })
    renderRepository([ROOT, gone])

    expect(screen.getByRole('button', { name: 'Remove worktree gone' })).toBeDefined()
  })
})

describe('ProjectRepository, Remove worktree confirmation', () => {
  function openFor(name: string) {
    fireEvent.click(screen.getByRole('button', { name: `Remove worktree ${name}` }))
  }

  it('opens a dialog naming the worktree and its path, saying the branch is kept', () => {
    renderRepository([ROOT, ALPHA])

    openFor('alpha')

    const dialog = screen.getByRole('dialog', { name: 'Remove worktree alpha?' })
    expect(dialog.textContent).toContain('/code/my-app-alpha')
    expect(dialog.textContent).toContain('branch is kept with its commits')
    expect(screen.getByRole('button', { name: 'Remove worktree' })).toBeDefined()
    expect(screen.getByRole('button', { name: 'Keep worktree' })).toBeDefined()
  })

  it('puts the focus on "Keep worktree" first', () => {
    renderRepository([ROOT, ALPHA])

    openFor('alpha')

    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Keep worktree' }))
  })

  it.each([
    ['the Keep worktree button', () => fireEvent.click(screen.getByRole('button', { name: 'Keep worktree' }))],
    ['Escape', () => fireEvent.keyDown(document, { key: 'Escape' })],
  ])('closes on %s without removing anything', (_, close) => {
    const fetchStub = stubFetch(() => new Response(null, { status: 204 }))
    renderRepository([ROOT, ALPHA])
    openFor('alpha')

    close()

    expect(screen.queryByRole('dialog')).toBeNull()
    expect(fetchStub).not.toHaveBeenCalled()
  })

  it('sends the removal with force false, then closes and refreshes detail, repository and start points', async () => {
    const fetchStub = stubFetch(() => new Response(null, { status: 204 }))
    const client = new QueryClient()
    const invalidated = vi.spyOn(client, 'invalidateQueries')
    renderRepository([ROOT, ALPHA], client)
    openFor('alpha')

    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree' }))

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    const [url, init] = fetchStub.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe('/api/projects/4/worktrees/remove')
    expect(JSON.parse(init.body as string)).toEqual({ path: '/code/my-app-alpha', force: false })
    const keys = invalidated.mock.calls.map(([filter]) => filter?.queryKey)
    expect(keys).toContainEqual(projectKeys.detail('4'))
    expect(keys).toContainEqual(projectKeys.repository(4))
    expect(keys).toContainEqual(projectKeys.startPoints(4))
  })

  it('shows "Removing…" and disables the buttons while the removal is in progress', async () => {
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})))
    renderRepository([ROOT, ALPHA])
    openFor('alpha')

    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree' }))

    const removing = await screen.findByRole('button', { name: 'Removing…' })
    expect((removing as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByRole('button', { name: 'Keep worktree' }) as HTMLButtonElement).disabled).toBe(true)
  })

  it.each([422, 500])('shows the server message of a %i and stays open', async (status) => {
    stubFetch(() => new Response('git is not on the PATH', { status }))
    renderRepository([ROOT, ALPHA])
    openFor('alpha')

    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree' }))

    expect((await screen.findByRole('alert')).textContent).toBe('git is not on the PATH')
    expect(screen.getByRole('dialog')).toBeDefined()
  })

  it('shows the message of a 400 and refreshes the stale list', async () => {
    stubFetch(() => new Response('not a worktree of this project', { status: 400 }))
    const client = new QueryClient()
    const invalidated = vi.spyOn(client, 'invalidateQueries')
    renderRepository([ROOT, ALPHA], client)
    openFor('alpha')

    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree' }))

    expect((await screen.findByRole('alert')).textContent).toBe('not a worktree of this project')
    expect(screen.getByRole('dialog')).toBeDefined()
    const keys = invalidated.mock.calls.map(([filter]) => filter?.queryKey)
    expect(keys).toContainEqual(projectKeys.detail('4'))
    expect(keys).toContainEqual(projectKeys.repository(4))
    expect(keys).toContainEqual(projectKeys.startPoints(4))
  })
})
