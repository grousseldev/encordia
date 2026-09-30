import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { TerminalRow } from '../bindings/TerminalRow'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { projectRow, sessionRow, templateRow, terminalRow, workflowRow } from '../test-data'
import { ProjectNotFound, ProjectView } from './ProjectView'

function render(
  detail: Omit<ProjectDetail, 'worktrees'>,
  terminals: TerminalRow[] = [],
  templates: TemplateRow[] | null = [],
  workflows: WorkflowRow[] | null = [],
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
        onCloseTerminal={() => {}}
        closingTerminal={false}
      />
    </MemoryRouter>,
  )
}

describe('ProjectView', () => {
  it("summarizes the project: name, root, session count and cost", () => {
    const markup = render({
      project: projectRow({
        root: '/Users/demo/code/my-app',
        session_count: 7,
        cost: { kind: 'estimated', usd: 3.5 },
      }),
      sessions: [sessionRow()],
    })

    expect(markup).toContain('my-app')
    expect(markup).toContain('/Users/demo/code/my-app')
    expect(markup).toContain('7 sessions')
    expect(markup).toContain('~$3.5000')
  })

  it("lists the project's sessions without a Project column, marking those run in a worktree", () => {
    const markup = render({
      project: projectRow(),
      sessions: [
        sessionRow({
          session_id: 'in-worktree',
          project: { id: 1, root: '/Users/demo/code/my-app', worktree: 'feat-x' },
        }),
      ],
    })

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
    const markup = render({ project: projectRow({ session_count: 0 }), sessions: [] })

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
    expect(markup).not.toContain('.vibetrace/workflows')
  })
})

describe('ProjectView, workflows (spec #97)', () => {
  it("lists the project's Workflows in a Workflows section", () => {
    const markup = render({ project: projectRow({ id: 4 }), sessions: [] }, [], [], [
      workflowRow({ id: 9, name: 'Release 1.2' }),
    ])

    expect(markup).toContain('Workflows')
    expect(markup).toContain('href="/workflows/9"')
    expect(markup).toContain('Release 1.2')
  })

  it("says Workflows are launched from a template's page when the project has none", () => {
    const markup = render({ project: projectRow({ id: 4 }), sessions: [] })

    expect(markup).toContain('Workflows are launched from a template')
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
    expect(markup).toContain('href="/"')
  })
})
