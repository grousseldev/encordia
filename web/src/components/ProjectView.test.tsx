import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import { projectRow, sessionRow } from '../test-data'
import { ProjectNotFound, ProjectView } from './ProjectView'

function render(detail: Omit<ProjectDetail, 'worktrees'>) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectView detail={{ ...detail, worktrees: [] }} onSetHidden={() => {}} pending={false} />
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
