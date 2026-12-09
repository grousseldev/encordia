// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import { projectKeys } from '../lib/api'
import { cdCommand } from '../lib/cdCommand'
import { vscodeUrl } from '../lib/vscodeUrl'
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

function repositoryTree(
  statuses: RepositoryStatus[] | null,
  client: QueryClient,
  error: string | null = null,
) {
  return (
    <MemoryRouter>
      <QueryClientProvider client={client}>
        <ProjectRepository
          projectId={4}
          statuses={statuses}
          error={error}
          refreshing={false}
          onRefresh={() => {}}
        />
      </QueryClientProvider>
    </MemoryRouter>
  )
}

function renderRepository(
  statuses: RepositoryStatus[],
  client = new QueryClient(),
  { expandWorktrees = true } = {},
) {
  render(repositoryTree(statuses, client))
  if (expandWorktrees && statuses.length > 1) {
    fireEvent.click(screen.getByRole('button', { name: /^Show worktrees/ }))
  }
  return client
}

function blockOf(name: string) {
  const block = screen.getByText(name).closest('div.rounded')
  expect(block).not.toBeNull()
  return within(block as HTMLElement)
}

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('ProjectRepository, the Directory command button and the Open in VS Code link', () => {
  const GONE = repositoryStatus({
    name: 'gone',
    path: '/code/my-app-gone',
    state: 'unavailable',
    reason: 'directory does not exist',
  })

  it.each([
    ['my-app', '/code/my-app'],
    ['alpha', '/code/my-app-alpha'],
    ['gone', '/code/my-app-gone'],
  ])('shows the Directory command button and the VS Code link of %s', (name, path) => {
    renderRepository([ROOT, ALPHA, GONE])
    const block = blockOf(name)

    expect(block.getByRole('link', { name: 'Open in VS Code' }).getAttribute('href')).toBe(vscodeUrl(path))
    fireEvent.click(block.getByRole('button', { name: 'Copy cd command' }))
    expect(block.getByRole('dialog').textContent).toContain(cdCommand(path))
  })
})

describe('ProjectRepository, worktrees toggle', () => {
  it('hides the worktree blocks by default and shows only the root', () => {
    renderRepository([ROOT, ALPHA, BETA], new QueryClient(), { expandWorktrees: false })

    expect(screen.getByText('my-app')).not.toBeNull()
    expect(screen.queryByText('alpha')).toBeNull()
    expect(screen.queryByRole('button', { name: /^Remove worktree/ })).toBeNull()
    const toggle = screen.getByRole('button', { name: 'Show worktrees (2)' })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
  })

  it('shows every worktree block, then hides them again', () => {
    renderRepository([ROOT, ALPHA, BETA], new QueryClient(), { expandWorktrees: false })

    fireEvent.click(screen.getByRole('button', { name: 'Show worktrees (2)' }))
    expect(screen.getByText('alpha')).not.toBeNull()
    expect(screen.getByText('beta')).not.toBeNull()
    const toggle = screen.getByRole('button', { name: 'Hide worktrees (2)' })
    expect(toggle.getAttribute('aria-expanded')).toBe('true')

    fireEvent.click(toggle)
    expect(screen.queryByText('alpha')).toBeNull()
  })

  it('renders no toggle without a worktree', () => {
    renderRepository([ROOT], new QueryClient(), { expandWorktrees: false })

    expect(screen.queryByRole('button', { name: /worktrees/ })).toBeNull()
  })

  it('keeps an open removal confirmation when the list is hidden', () => {
    renderRepository([ROOT, ALPHA])
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree alpha' }))
    fireEvent.click(screen.getByRole('button', { name: 'Hide worktrees (1)' }))

    expect(screen.queryByRole('button', { name: 'Remove worktree alpha' })).toBeNull()
    expect(screen.getByRole('button', { name: 'Show worktrees (1)' })).not.toBeNull()
    expect(screen.getByRole('dialog', { name: 'Remove worktree alpha?' })).not.toBeNull()
  })

  it('shows the error while the worktrees are hidden and once they are shown', () => {
    render(repositoryTree([ROOT, ALPHA], new QueryClient(), 'git failed'))

    expect(screen.getByText('git failed')).not.toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Show worktrees (1)' }))
    expect(screen.getByText('git failed')).not.toBeNull()
  })

  it('shows the blocks in the order given and the reason of an unavailable worktree', () => {
    const bravo = repositoryStatus({
      name: 'bravo',
      path: '/code/my-app-bravo',
      state: 'unavailable',
      reason: 'directory /code/my-app-bravo does not exist',
    })
    renderRepository([ROOT, ALPHA, bravo])

    const [root, alpha, bravoName] = ['my-app', 'alpha', 'bravo'].map((name) => screen.getByText(name))
    expect(root.compareDocumentPosition(alpha) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(alpha.compareDocumentPosition(bravoName) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(
      blockOf('bravo').getByText('unavailable: directory /code/my-app-bravo does not exist'),
    ).not.toBeNull()
  })

  it('keeps the worktrees shown when a Refresh brings new statuses', () => {
    const client = new QueryClient()
    const { rerender } = render(repositoryTree([ROOT, ALPHA, BETA], client))
    fireEvent.click(screen.getByRole('button', { name: 'Show worktrees (2)' }))

    rerender(
      repositoryTree(
        [
          repositoryStatus({ name: 'my-app', path: '/code/my-app' }),
          repositoryStatus({ name: 'alpha', path: '/code/my-app-alpha' }),
          repositoryStatus({ name: 'beta', path: '/code/my-app-beta' }),
        ],
        client,
      ),
    )

    expect(screen.getByText('alpha')).not.toBeNull()
    expect(screen.getByText('beta')).not.toBeNull()
    expect(screen.getByRole('button', { name: 'Hide worktrees (2)' })).not.toBeNull()
  })

  it('shows the first read message and no toggle before any status', () => {
    render(repositoryTree(null, new QueryClient()))

    expect(screen.getByText('Reading repository…')).not.toBeNull()
    expect(screen.queryByRole('button', { name: /worktrees/ })).toBeNull()
  })
})

describe('ProjectRepository, Remove worktree button', () => {
  it('has one button per worktree and none on the root', () => {
    renderRepository([ROOT, ALPHA, BETA])

    expect(screen.getAllByRole('button', { name: /^Remove worktree/ })).toHaveLength(2)
    expect(blockOf('my-app').queryAllByRole('button', { name: /^Remove worktree/ })).toHaveLength(0)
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

describe('ProjectRepository, Remove worktree refusals that block', () => {
  const BLOCKED = {
    kind: 'blocked',
    blockers: [
      { kind: 'terminal', terminal_id: 'term-9' },
      { kind: 'workflow', workflow_id: 7, name: 'ship it', status: 'stopped' },
      { kind: 'locked', reason: 'on a USB drive' },
    ],
  }

  function blockedResponse() {
    return new Response(JSON.stringify(BLOCKED), {
      status: 409,
      headers: { 'content-type': 'application/json' },
    })
  }

  function confirm() {
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree' }))
  }

  it('shows one message per blocker, with links to the Terminal and the Workflow, and no checkbox', async () => {
    stubFetch(blockedResponse)
    renderRepository([ROOT, ALPHA])
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree alpha' }))

    confirm()

    const terminal = await screen.findByRole('link', {
      name: 'A Terminal runs in this worktree: close it first',
    })
    expect(terminal.getAttribute('href')).toBe('/terminals/term-9')
    const workflow = screen.getByRole('link', {
      name: 'Workflow ship it is stopped in this worktree: cancel it first',
    })
    expect(workflow.getAttribute('href')).toBe('/workflows/7')
    expect(
      screen.getByText(
        'This worktree is locked (on a USB drive): unlock it with `git worktree unlock`',
      ),
    ).toBeDefined()
    expect(screen.queryByRole('checkbox')).toBeNull()
  })

  it('stays open and sends the removal again, still not forced, when confirmed again', async () => {
    const fetchStub = stubFetch(blockedResponse)
    renderRepository([ROOT, ALPHA])
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree alpha' }))
    confirm()
    await screen.findByRole('link', { name: /A Terminal runs/ })

    confirm()

    await waitFor(() => expect(fetchStub).toHaveBeenCalledTimes(2))
    await screen.findByRole('link', { name: /A Terminal runs/ })
    expect(screen.getByRole('dialog')).toBeDefined()
    const [, init] = fetchStub.mock.calls[1] as unknown as [string, RequestInit]
    expect(JSON.parse(init.body as string)).toEqual({ path: '/code/my-app-alpha', force: false })
  })

  it('closes once the second confirmation goes through', async () => {
    let answers = [blockedResponse(), new Response(null, { status: 204 })]
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(answers.shift() as Response)))
    renderRepository([ROOT, ALPHA])
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree alpha' }))
    confirm()
    await screen.findByRole('link', { name: /A Terminal runs/ })

    confirm()

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  })
})

describe('ProjectRepository, Remove worktree refusal that would discard work', () => {
  const DISCARDABLE = { kind: 'discardable', uncommitted_files: 3, unkept_commits: 1 }

  function discardableResponse() {
    return new Response(JSON.stringify(DISCARDABLE), {
      status: 409,
      headers: { 'content-type': 'application/json' },
    })
  }

  function confirm() {
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree' }))
  }

  async function openAndGetRefused() {
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree alpha' }))
    confirm()
    return screen.findByRole('checkbox', {
      name: 'Discard 3 uncommitted files and 1 commit on no branch',
    })
  }

  it('shows the unchecked checkbox, counting what would be lost, and keeps the dialog open', async () => {
    stubFetch(discardableResponse)
    renderRepository([ROOT, ALPHA])

    const checkbox = (await openAndGetRefused()) as HTMLInputElement

    expect(checkbox.checked).toBe(false)
    expect(screen.getByRole('dialog')).toBeDefined()
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('keeps the confirm button disabled until the box is checked', async () => {
    stubFetch(discardableResponse)
    renderRepository([ROOT, ALPHA])
    const checkbox = await openAndGetRefused()
    const confirmButton = screen.getByRole('button', { name: 'Remove worktree' }) as HTMLButtonElement
    expect(confirmButton.disabled).toBe(true)

    fireEvent.click(checkbox)
    expect(confirmButton.disabled).toBe(false)

    fireEvent.click(checkbox)
    expect(confirmButton.disabled).toBe(true)
  })

  it('sends the second removal with force true, then closes and refreshes the three queries', async () => {
    const answers = [discardableResponse(), new Response(null, { status: 204 })]
    const fetchStub = vi.fn(() => Promise.resolve(answers.shift() as Response))
    vi.stubGlobal('fetch', fetchStub)
    const client = new QueryClient()
    const invalidated = vi.spyOn(client, 'invalidateQueries')
    renderRepository([ROOT, ALPHA], client)
    fireEvent.click(await openAndGetRefused())

    confirm()

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    const [, first] = fetchStub.mock.calls[0] as unknown as [string, RequestInit]
    const [, second] = fetchStub.mock.calls[1] as unknown as [string, RequestInit]
    expect(JSON.parse(first.body as string)).toEqual({ path: '/code/my-app-alpha', force: false })
    expect(JSON.parse(second.body as string)).toEqual({ path: '/code/my-app-alpha', force: true })
    const keys = invalidated.mock.calls.map(([filter]) => filter?.queryKey)
    expect(keys).toContainEqual(projectKeys.detail('4'))
    expect(keys).toContainEqual(projectKeys.repository(4))
    expect(keys).toContainEqual(projectKeys.startPoints(4))
  })

  it('shows no checkbox for a worktree that is blocked, even if work would also be lost', async () => {
    stubFetch(
      () =>
        new Response(
          JSON.stringify({ kind: 'blocked', blockers: [{ kind: 'locked', reason: null }] }),
          { status: 409, headers: { 'content-type': 'application/json' } },
        ),
    )
    renderRepository([ROOT, ALPHA])
    fireEvent.click(screen.getByRole('button', { name: 'Remove worktree alpha' }))

    confirm()

    await screen.findByText(/This worktree is locked/)
    expect(screen.queryByRole('checkbox')).toBeNull()
  })
})
