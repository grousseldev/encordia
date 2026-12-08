import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { TerminalRow } from '../bindings/TerminalRow'
import type { TriggerRow } from '../bindings/TriggerRow'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import {
  projectRow,
  repositoryStatus,
  sessionRow,
  templateRow,
  terminalRow,
  triggerPause,
  triggerRow,
  workflowRow,
} from '../test-data'
import { ProjectNotFound, ProjectView, type RepositoryState } from './ProjectView'
import type { ProjectTab } from '../lib/projectTab'

function render(
  detail: Omit<ProjectDetail, 'worktrees'>,
  terminals: TerminalRow[] = [],
  templates: TemplateRow[] | null = [],
  workflows: WorkflowRow[] | null = [],
  repository: Partial<RepositoryState> = {},
  tab: ProjectTab = 'overview',
  triggers: TriggerRow[] | null = [],
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectView
        detail={{ ...detail, worktrees: [] }}
        onSetHidden={() => {}}
        pending={false}
        sessions={[]}
        terminals={terminals}
        templates={templates}
        workflows={workflows}
        launch={{ error: null, pending: false, onSubmit: () => {}, onReset: () => {} }}
        run={{
          open: null,
          startPoints: { points: null, error: null },
          error: null,
          pending: false,
          onOpen: () => {},
          onSubmit: () => {},
          onClose: () => {},
        }}
        triggers={{
          triggers,
          error: null,
          actionError: null,
          busy: false,
          pause: { state: triggerPause(), error: null, busy: false, onSet: () => {} },
          onDisarm: () => {},
          arm: {
            open: null,
            startPoints: { points: null, error: null },
            error: null,
            pending: false,
            onOpen: () => {},
            onSubmit: () => {},
            onClose: () => {},
          },
        }}
        onCloseTerminal={() => {}}
        repository={{
          statuses: null,
          error: null,
          refreshing: false,
          onRefresh: () => {},
          ...repository,
        }}
        closingTerminal={false}
        tab={tab}
        onTab={() => {}}
        stats={{ stats: { cost_points: [], time_points: [], templates: [] }, error: null }}
        context={{ context: null, error: null }}
      />
    </MemoryRouter>,
  )
}

describe('ProjectView tabs', () => {
  const project = { project: projectRow({ id: 3, root: '/Users/demo/code/my-app' }), sessions: [sessionRow()] }
  const workflows = [workflowRow({ id: 9, name: 'Release 1.2' })]
  const renderTab = (tab: ProjectTab) => render(project, [], [templateRow()], workflows, {}, tab)

  it('offers Overview, Workflows, Stats, Sessions and Project context in that order, Overview on screen by default', () => {
    const markup = render(project)

    expect(markup).toMatch(/aria-selected="true"[^>]*>Overview</)
    expect(markup).toMatch(/aria-selected="false"[^>]*>Workflows</)
    expect(markup).toMatch(/aria-selected="false"[^>]*>Stats</)
    expect(markup).toMatch(/aria-selected="false"[^>]*>Sessions</)
    expect(markup).toMatch(/aria-selected="false"[^>]*>Project context</)
    const labels = ['>Overview<', '>Workflows<', '>Stats<', '>Sessions<', '>Project context<'].map((label) =>
      markup.indexOf(label),
    )
    expect(labels).toEqual([...labels].sort((a, b) => a - b))
  })

  it('keeps the header strip above every tab', () => {
    for (const tab of ['overview', 'workflows', 'sessions', 'stats', 'context'] as const) {
      expect(renderTab(tab)).toContain('Last activity')
    }
  })

  it('shows Repository, Terminals and Templates in Overview, and neither Workflows nor sessions', () => {
    const markup = renderTab('overview')

    expect(markup).toContain('Repository')
    expect(markup).toContain('Terminals')
    expect(markup).toContain('New session')
    expect(markup).toContain('href="/projects/3/templates/feature"')
    expect(markup).not.toContain('href="/workflows/9"')
    expect(markup).not.toContain('<table')
  })

  it('shows only the Workflows section in the Workflows tab', () => {
    const markup = renderTab('workflows')

    expect(markup).toContain('href="/workflows/9"')
    expect(markup).not.toContain('Repository')
    expect(markup).not.toContain('Terminals')
    expect(markup).not.toContain('Templates')
    expect(markup).not.toContain('<table')
  })

  it('shows only the sessions table in the Sessions tab', () => {
    const markup = renderTab('sessions')

    expect(markup).toContain('<table')
    expect(markup).not.toContain('Repository')
    expect(markup).not.toContain('Terminals')
    expect(markup).not.toContain('Templates')
    expect(markup).not.toContain('href="/workflows/9"')
  })

  it('shows the Stats tab instead of the overview when it is selected', () => {
    const markup = renderTab('stats')

    expect(markup).toContain('Cost over time')
    expect(markup).not.toContain('Terminals')
    expect(markup).not.toContain('<table')
  })

  it('gives "No project" no tabs at all, and its sessions table whatever the tab says', () => {
    for (const tab of ['overview', 'workflows', 'sessions', 'stats', 'context'] as const) {
      const markup = render(
        {
          project: projectRow({ id: null, root: null }),
          sessions: [sessionRow()],
        },
        [],
        [],
        [],
        {},
        tab,
      )

      expect(markup).not.toContain('role="tab"')
      expect(markup).not.toContain('Stats')
      expect(markup).toContain('<table')
    }
  })
})

describe('ProjectView', () => {
  it("summarizes the project: name, root, session count and cost", () => {
    const markup = render({
      project: projectRow({
        root: '/Users/demo/code/my-app',
        session_count: 7,
        cost: { kind: 'estimated', usd: 3.5, unknown_calls: 0 },
      }),
      sessions: [sessionRow()],
    })

    expect(markup).toContain('my-app')
    expect(markup).toContain('/Users/demo/code/my-app')
    expect(markup).toContain('7 sessions')
    expect(markup).toContain('~$3.5000')
  })

  it("lists the project's sessions without a Project column, marking those run in a worktree", () => {
    const markup = render(
      {
        project: projectRow(),
        sessions: [
          sessionRow({
            session_id: 'in-worktree',
            project: { id: 1, root: '/Users/demo/code/my-app', worktree: 'feat-x' },
          }),
        ],
      },
      [],
      [],
      [],
      {},
      'sessions',
    )

    expect(markup).toContain('worktree feat-x')
    expect(markup).not.toContain('>Project<')
  })

  it('offers to hide a visible project', () => {
    const markup = render({ project: projectRow({ hidden: false }), sessions: [] })

    expect(markup).toContain('Hide project')
    expect(markup).not.toContain('Unhide project')
    expect(markup).not.toContain('>hidden<')
  })

  it('marks a hidden project and offers to unhide it', () => {
    const markup = render({ project: projectRow({ hidden: true }), sessions: [] })

    expect(markup).toContain('Unhide project')
    expect(markup).toContain('>hidden<')
  })

  it('names the virtual project "No project", with no root and no way to hide it', () => {
    const markup = render({
      project: projectRow({ id: null, root: null, session_count: 1 }),
      sessions: [sessionRow({ cwd: null, project: null })],
    })

    expect(markup).toContain('No project')
    expect(markup).not.toContain('Hide project')
    expect(markup).toContain('1 session<')
  })

  it('says so when the project has no session yet', () => {
    const markup = render(
      { project: projectRow({ session_count: 0 }), sessions: [] },
      [],
      [],
      [],
      {},
      'sessions',
    )

    expect(markup).toContain('No session in this project yet')
    expect(markup).not.toContain('<table')
  })
})

describe('ProjectView, part b', () => {
  it('offers a New session button, the form closed until it is clicked', () => {
    const markup = render({ project: projectRow(), sessions: [] })

    expect(markup).toContain('New session')
    expect(markup).not.toContain('aria-label="Model"')
  })

  it('has no New session button and no Terminals section for "No project"', () => {
    const markup = render({
      project: projectRow({ id: null, root: null, session_count: 1 }),
      sessions: [sessionRow({ cwd: null, project: null })],
    })

    expect(markup).not.toContain('New session')
    expect(markup).not.toContain('Terminals')
  })

  it("lists the project's Terminals", () => {
    const markup = render({ project: projectRow(), sessions: [] }, [terminalRow({ id: 't7' })])

    expect(markup).toContain('Terminals')
    expect(markup).toContain('href="/terminals/t7"')
  })
})

describe('ProjectView, templates (spec #87)', () => {
  it("lists the project's templates in a Templates section", () => {
    const markup = render(
      { project: projectRow({ id: 4 }), sessions: [] },
      [],
      [templateRow({ name: 'feature', step_count: 9 })],
    )

    expect(markup).toContain('Templates')
    expect(markup).toContain('href="/projects/4/templates/feature"')
  })

  it('has no Templates section for "No project"', () => {
    const markup = render(
      {
        project: projectRow({ id: null, root: null, session_count: 1 }),
        sessions: [sessionRow({ cwd: null, project: null })],
      },
      [],
      [templateRow()],
    )

    expect(markup).not.toContain('Templates')
    expect(markup).not.toContain('.encordia/workflows')
  })
})

describe('ProjectView, triggers (spec #387)', () => {
  it('lists the triggers of the project in a Triggers section of the Overview', () => {
    const markup = render(
      { project: projectRow({ id: 4 }), sessions: [] },
      [],
      [],
      [],
      {},
      'overview',
      [triggerRow({ name: 'nightly', state: 'armed' })],
    )

    expect(markup).toContain('Triggers')
    expect(markup).toContain('>nightly<')
    expect(markup).toContain('>Re-arm<')
  })

  it('has no Triggers section for "No project"', () => {
    const markup = render(
      {
        project: projectRow({ id: null, root: null, session_count: 1 }),
        sessions: [sessionRow({ cwd: null, project: null })],
      },
      [],
      [],
      [],
      {},
      'overview',
      [triggerRow()],
    )

    expect(markup).not.toContain('Triggers')
    expect(markup).not.toContain('.encordia/triggers')
  })
})

describe('ProjectView, workflows (spec #97)', () => {
  it("lists the project's Workflows in a Workflows section", () => {
    const markup = render(
      { project: projectRow({ id: 4 }), sessions: [] },
      [],
      [],
      [workflowRow({ id: 9, name: 'Release 1.2' })],
      {},
      'workflows',
    )

    expect(markup).toContain('Workflows')
    expect(markup).toContain('href="/workflows/9"')
    expect(markup).toContain('Release 1.2')
  })

  it('has no Workflows section for "No project"', () => {
    const markup = render(
      {
        project: projectRow({ id: null, root: null, session_count: 1 }),
        sessions: [sessionRow({ cwd: null, project: null })],
      },
      [],
      [],
      [workflowRow()],
    )

    expect(markup).not.toContain('Workflows')
    expect(markup).not.toContain('href="/workflows/')
  })
})

describe('ProjectNotFound', () => {
  it('links back to the project list', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <ProjectNotFound projectId="99" />
      </MemoryRouter>,
    )

    expect(markup).toContain('Project not found')
    expect(markup).toContain('href="/projects"')
  })
})

describe('ProjectView, repository (spec #191)', () => {
  const renderRepository = (statuses: RepositoryStatus[] | null, rest: Partial<RepositoryState> = {}) =>
    render({ project: projectRow({ id: 4 }), sessions: [] }, [], [], [], { statuses, ...rest })

  it('puts a Repository section under the header, before the Terminals', () => {
    const markup = renderRepository([repositoryStatus()])

    expect(markup).toContain('>Repository<')
    expect(markup.indexOf('>Repository<')).toBeLessThan(markup.indexOf('>Terminals<'))
  })

  it('has no Repository section for "No project"', () => {
    const markup = render(
      {
        project: projectRow({ id: null, root: null, session_count: 1 }),
        sessions: [sessionRow({ cwd: null, project: null })],
      },
      [],
      [],
      [],
      { statuses: [repositoryStatus()] },
    )

    expect(markup).not.toContain('Repository')
  })

  it('says the repository is being read until the first answer', () => {
    const markup = renderRepository(null)

    expect(markup).toContain('Reading repository…')
  })

  it('renders the rest of the page while the Repository status has not arrived', () => {
    const markup = renderRepository(null)

    expect(markup).toContain('Reading repository…')
    expect(markup).toContain('>Terminals<')
    expect(markup).toContain('>Workflows<')
  })

  it('shows a route error in the section, with a Refresh button that can be clicked again', () => {
    const markup = renderRepository(null, { error: 'Could not read the repository.' })

    expect(markup).toContain('Could not read the repository.')
    expect(markup).not.toContain('Reading repository…')
    expect(markup).not.toMatch(/<button[^>]* disabled=""[^>]*>Refresh</)
  })

  it('disables Refresh while a read is in flight', () => {
    const markup = renderRepository([repositoryStatus()], { refreshing: true })

    expect(markup).toMatch(/<button[^>]* disabled=""[^>]*>Refresh</)
  })

  it('shows the directory name, its path and its branch, "clean" when nothing is uncommitted', () => {
    const markup = renderRepository([
      repositoryStatus({ name: 'my-app', path: '/Users/demo/code/my-app' }),
    ])

    expect(markup).toContain('my-app')
    expect(markup).toContain('/Users/demo/code/my-app')
    expect(markup).toContain('main')
    expect(markup).toContain('clean')
  })

  it('shows one block per directory in the order given, each with its name and path', () => {
    const markup = renderRepository([
      repositoryStatus({ name: 'my-app', path: '/code/my-app' }),
      repositoryStatus({ name: 'alpha', path: '/code/my-app-alpha' }),
      repositoryStatus({
        name: 'bravo',
        path: '/code/my-app-bravo',
        state: 'unavailable',
        reason: 'directory /code/my-app-bravo does not exist',
        head: null,
      }),
    ])

    const positions = ['my-app<', 'alpha<', 'bravo<'].map((name) => markup.indexOf(name))
    expect(positions.every((position) => position >= 0)).toBe(true)
    expect(positions).toEqual([...positions].sort((a, b) => a - b))
    expect(markup).toContain('/code/my-app-alpha')
    expect(markup).toContain('/code/my-app-bravo')
    expect(markup).toContain('directory /code/my-app-bravo does not exist')
  })

  it('shows a detached HEAD with its short sha, and an unborn one with "no commit yet"', () => {
    const detached = renderRepository([
      repositoryStatus({ head: { branch: null, sha: 'abcdef0123456789abcdef0123456789abcdef01' } }),
    ])
    const unborn = renderRepository([
      repositoryStatus({ head: { branch: 'trunk', sha: null } }),
    ])

    expect(detached).toContain('detached at')
    expect(detached).toContain('abcdef0<')
    expect(detached).not.toContain('abcdef01<')
    expect(unborn).toContain('trunk')
    expect(unborn).toContain('no commit yet')
  })

  it('shows the upstream with its counts, "no upstream", and a gone upstream with its name', () => {
    const tracked = renderRepository([
      repositoryStatus({ upstream: { ref: 'origin/feat', gone: false, ahead: 2, behind: 1 } }),
    ])
    const none = renderRepository([repositoryStatus({ upstream: null })])
    const gone = renderRepository([
      repositoryStatus({ upstream: { ref: 'origin/feat', gone: true, ahead: null, behind: null } }),
    ])

    expect(tracked).toContain('vs <code')
    expect(tracked).toContain('origin/feat')
    expect(tracked).toContain('+2 −1')
    expect(none).toContain('no upstream')
    expect(gone).toContain('upstream')
    expect(gone).toContain('origin/feat')
    expect(gone).toContain('is gone')
    expect(gone).not.toContain('+')
  })

  it('shows the Default branch with its counts, or "no default branch known"', () => {
    const known = renderRepository([
      repositoryStatus({
        upstream: { ref: 'origin/feat', gone: false, ahead: 2, behind: 1 },
        default_branch: { ref: 'origin/main', ahead: 5, behind: 3 },
      }),
    ])
    const detached = renderRepository([
      repositoryStatus({
        head: { branch: null, sha: 'abcdef0123456789abcdef0123456789abcdef01' },
        default_branch: { ref: 'origin/master', ahead: 0, behind: 4 },
      }),
    ])
    const none = renderRepository([repositoryStatus({ default_branch: null })])

    expect(known).toContain('origin/main')
    expect(known).toContain('+5 −3')
    expect(known).toContain('origin/feat')
    expect(known).toContain('+2 −1')
    expect(detached).toContain('origin/master')
    expect(detached).toContain('+0 −4')
    expect(none).toContain('no default branch known')
    expect(known).not.toContain('no default branch known')
  })

  it('shows no Default branch line for an unborn HEAD, which has nothing to compare', () => {
    const markup = renderRepository([
      repositoryStatus({ head: { branch: 'trunk', sha: null }, last_commit: null }),
    ])

    expect(markup).not.toContain('default branch')
  })

  it('shows a single line when the upstream is the Default branch', () => {
    const markup = renderRepository([
      repositoryStatus({
        upstream: { ref: 'origin/main', gone: false, ahead: 2, behind: 1 },
        default_branch: { ref: 'origin/main', ahead: 2, behind: 1 },
      }),
    ])

    expect(markup.split('origin/main')).toHaveLength(2)
    expect(markup.split('+2 −1')).toHaveLength(2)
    expect(markup).not.toContain('no default branch known')
  })

  it('counts the uncommitted files per kind, omitting the kinds with none', () => {
    const markup = renderRepository([
      repositoryStatus({
        files: [
          { path: 'a.rs', kind: 'staged' },
          { path: 'b.rs', kind: 'modified' },
          { path: 'a.rs', kind: 'modified' },
          { path: 'c.txt', kind: 'untracked' },
        ],
      }),
    ])

    expect(markup).toContain('1 staged · 2 modified · 1 untracked')
    expect(markup).not.toContain('conflicted')
    expect(markup).not.toContain('clean')
  })

  it('lists the files collapsed by default, grouped staged, modified, untracked, conflicted', () => {
    const markup = renderRepository([
      repositoryStatus({
        files: [
          { path: 'clash.txt', kind: 'conflicted' },
          { path: 'new.txt', kind: 'untracked' },
          { path: 'edited.rs', kind: 'modified' },
          { path: 'added.rs', kind: 'staged' },
        ],
      }),
    ])

    expect(markup).toContain('<details')
    expect(markup).not.toMatch(/<details[^>]* open/)
    const order = ['added.rs', 'edited.rs', 'new.txt', 'clash.txt'].map((path) => markup.indexOf(path))
    expect(order.every((position) => position > 0)).toBe(true)
    expect(order).toEqual([...order].sort((a, b) => a - b))
  })

  it('shows the last commit as its short sha and subject', () => {
    const markup = renderRepository([
      repositoryStatus({
        last_commit: { sha: 'abc1234def5678abc1234def5678abc1234def56', subject: 'fix the parser' },
      }),
    ])

    expect(markup).toContain('abc1234')
    expect(markup).not.toContain('abc1234d')
    expect(markup).toContain('fix the parser')
  })

  it('shows no last commit line for an unborn HEAD', () => {
    const markup = renderRepository([
      repositoryStatus({ head: { branch: 'trunk', sha: null }, last_commit: null }),
    ])

    expect(markup).not.toContain('Last commit')
  })

  it('shows a badge for the operation in progress, and none otherwise', () => {
    const rebasing = renderRepository([repositoryStatus({ operation: 'rebase' })])
    const picking = renderRepository([repositoryStatus({ operation: 'cherry-pick' })])
    const quiet = renderRepository([repositoryStatus({ operation: null })])

    expect(rebasing).toContain('>rebase<')
    expect(picking).toContain('>cherry-pick<')
    for (const word of ['merge', 'rebase', 'cherry-pick', 'revert', 'bisect']) {
      expect(quiet).not.toContain(`>${word}<`)
    }
  })

  it('shows an unavailable directory with its reason and nothing else', () => {
    const markup = renderRepository([
      repositoryStatus({ name: 'plain', path: '/Users/demo/plain', state: 'unavailable', reason: 'no git repository', head: null }),
    ])

    expect(markup).toContain('plain')
    expect(markup).toContain('/Users/demo/plain')
    expect(markup).toContain('unavailable')
    expect(markup).toContain('no git repository')
    expect(markup).not.toContain('clean')
    expect(markup).not.toContain('<details')
  })
})
