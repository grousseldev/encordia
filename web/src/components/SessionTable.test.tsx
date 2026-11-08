import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { SessionRow } from '../bindings/SessionRow'
import { sessionRow } from '../test-data'
import { SessionTable } from './SessionTable'

function render(rows: SessionRow[], showProject: boolean) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <SessionTable rows={rows} showProject={showProject} />
    </MemoryRouter>,
  )
}

describe('SessionTable', () => {
  it("shows a session's project name, linked to the project page, when the Project column is on", () => {
    const markup = render(
      [sessionRow({ project: { id: 12, root: '/Users/demo/code/my-app', worktree: null } })],
      true,
    )

    expect(markup).toContain('>Project<')
    expect(markup).toContain('my-app')
    expect(markup).toContain('href="/projects/12"')
  })

  it('shows "No project" for a session without one, linked to /projects/none', () => {
    const markup = render([sessionRow({ cwd: null, project: null })], true)

    expect(markup).toContain('No project')
    expect(markup).toContain('href="/projects/none"')
  })

  it('leaves the Project column out on a project page', () => {
    const markup = render([sessionRow()], false)

    expect(markup).not.toContain('>Project<')
    expect(markup).not.toContain('href="/projects/')
    expect(markup).toContain('>Source<')
    expect(markup).toContain('demo-model')
  })

  it.each([
    ['claude-code', 'Claude Code'],
    ['omp', 'oh-my-pi'],
    ['opencode', 'OpenCode'],
  ])('labels a %s session %s', (source, label) => {
    const markup = render([sessionRow({ source })], true)

    expect(markup).toContain(label)
  })

  it.each([true, false])(
    'marks a session run in a worktree, with the worktree name (Project column %s)',
    (showProject) => {
      const markup = render(
        [sessionRow({ project: { id: 1, root: '/Users/demo/code/my-app', worktree: 'feat-x' } })],
        showProject,
      )

      expect(markup).toContain('worktree feat-x')
    },
  )

  it('shows no worktree badge for a session run in the repository itself', () => {
    expect(render([sessionRow()], true)).not.toContain('worktree')
  })

  it("keeps a session's own working directory as a tooltip", () => {
    const markup = render(
      [sessionRow({ cwd: '/Users/demo/code/my-app/web' })],
      false,
    )

    expect(markup).toContain('title="/Users/demo/code/my-app/web"')
  })

  it('keeps flagging sessions with parse issues', () => {
    const markup = render([sessionRow({ parse_issue_count: 2 })], true)

    expect(markup).toContain('parse issues')
  })

  it.each([true, false])(
    'shows the launched badge and the Session name of a launched session (Project column %s)',
    (showProject) => {
      const markup = render([sessionRow({ launched: true, name: 'refactor auth' })], showProject)

      expect(markup).toContain('launched')
      expect(markup).toContain('refactor auth')
    },
  )

  it('shows the launched badge with no name for a session launched unnamed', () => {
    const markup = render([sessionRow({ launched: true, name: null })], true)

    expect(markup).toContain('launched')
  })

  it('shows neither badge nor name for a session only found on disk', () => {
    const markup = render([sessionRow()], true)

    expect(markup).not.toContain('launched')
  })

  it.each([true, false])(
    "links a step's session to its Workflow (Project column %s)",
    (showProject) => {
      const markup = render(
        [
          sessionRow({
            workflow: { id: 7, name: 'Release run', step_id: 'implement', item_id: null },
          }),
        ],
        showProject,
      )

      expect(markup).toContain('Workflow Release run · step implement')
      expect(markup).toContain('href="/workflows/7"')
    },
  )

  it.each([true, false])(
    'badges the session of an agent check and links it to its trigger (Project column %s)',
    (showProject) => {
      const markup = render(
        [sessionRow({ trigger_check: { project_id: 1, name: 'rebase-my-prs' } })],
        showProject,
      )

      expect(markup).toContain('trigger check')
      expect(markup).toContain('href="/projects/1/triggers/rebase-my-prs"')
    },
  )

  it('shows no trigger check badge for a session no trigger ran', () => {
    expect(render([sessionRow()], true)).not.toContain('trigger check')
  })

  it('shows no Workflow badge for a session no step ran', () => {
    const markup = render([sessionRow()], true)

    expect(markup).not.toContain('Workflow')
  })
})
