import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import { repositoryStatus, sessionRow } from '../test-data'
import { ModelHint, NewSessionForm } from './NewSessionForm'

const sessions = [
  sessionRow({ source: 'claude-code', main_agent_model: 'claude-opus-5-5' }),
  sessionRow({ source: 'omp', main_agent_model: 'gpt-5' }),
]

const repositoryWithDefaultBranch = {
  statuses: [repositoryStatus({ default_branch: { ref: 'origin/main', ahead: 0, behind: 0 } })],
  error: null,
}

function render(
  error: string | null = null,
  repository: { statuses: RepositoryStatus[] | null; error: string | null } = repositoryWithDefaultBranch,
) {
  return renderToStaticMarkup(
    <NewSessionForm
      root="/Users/demo/code/my-app"
      worktrees={[{ name: 'feat-x', path: '/Users/demo/code/my-app-feat-x' }]}
      sessions={sessions}
      repository={repository}
      error={error}
      pending={false}
      onSubmit={() => {}}
      onCancel={() => {}}
    />,
  )
}

describe('NewSessionForm', () => {
  it('offers both Sources', () => {
    const markup = render()

    expect(markup).toContain('>Claude Code<')
    expect(markup).toContain('>oh-my-pi<')
  })

  it("suggests the first Source's models only", () => {
    const markup = render()

    expect(markup).toContain('value="claude-opus-5-5"')
    expect(markup).not.toContain('gpt-5')
  })

  it('offers the project root, then its worktrees, as working directories', () => {
    const markup = render()

    expect(markup).toContain('value="/Users/demo/code/my-app"')
    expect(markup).toContain('value="/Users/demo/code/my-app-feat-x"')
    expect(markup.indexOf('value="/Users/demo/code/my-app"')).toBeLessThan(
      markup.indexOf('value="/Users/demo/code/my-app-feat-x"'),
    )
    expect(markup).toContain('feat-x')
  })

  it('has an optional model, an optional name and a Start button', () => {
    const markup = render()

    expect(markup).toContain('aria-label="Model"')
    expect(markup).toContain('aria-label="Session name"')
    expect(markup).toContain('Start')
  })

  it("shows the server's message under the form", () => {
    const markup = render('invalid model')

    expect(markup).toContain('invalid model')
    expect(markup.indexOf('Start')).toBeLessThan(markup.indexOf('invalid model'))
  })

  it('shows no message when there is no error', () => {
    expect(render()).not.toContain('role="alert"')
  })

  it('hints provider/model next to the Model label for OpenCode only', () => {
    const hint = (source: 'claude-code' | 'omp' | 'opencode') =>
      renderToStaticMarkup(<ModelHint source={source} />)

    expect(hint('opencode')).toContain('provider/model')
    expect(hint('claude-code')).toBe('')
    expect(hint('omp')).toBe('')
  })

  it('shows no provider/model hint while the first Source is selected', () => {
    expect(render()).not.toContain('provider/model')
  })

  it('offers a new Session worktree, from the Default branch, after the existing directories', () => {
    const markup = render()

    expect(markup).toContain('New Session worktree')
    expect(markup).toContain('origin/main')
    expect(markup).not.toMatch(/<option[^>]*value="new-session-worktree"[^>]*disabled/)
    expect(markup.indexOf('value="/Users/demo/code/my-app-feat-x"')).toBeLessThan(
      markup.indexOf('value="new-session-worktree"'),
    )
  })

  it('disables the choice and states why when the root has no Default branch', () => {
    const markup = render(null, { statuses: [repositoryStatus({ default_branch: null })], error: null })

    expect(markup).toMatch(/<option[^>]*value="new-session-worktree"[^>]*disabled/)
    expect(markup).toContain('no Default branch')
  })

  it('disables the choice with the root’s reason when there is no repository', () => {
    const markup = render(null, {
      statuses: [repositoryStatus({ state: 'unavailable', reason: 'no git repository' })],
      error: null,
    })

    expect(markup).toMatch(/<option[^>]*value="new-session-worktree"[^>]*disabled/)
    expect(markup).toContain('no git repository')
  })

  it('shows the worktree name field only once the choice is selected', () => {
    expect(render()).not.toContain('aria-label="Worktree name"')
  })
})
