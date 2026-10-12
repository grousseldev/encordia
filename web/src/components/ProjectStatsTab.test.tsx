import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { ProjectStats } from '../bindings/ProjectStats'
import { ProjectStatsTab } from './ProjectStatsTab'

function render(stats: ProjectStats) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectStatsTab projectId={3} stats={stats} error={null} />
    </MemoryRouter>,
  )
}

describe('ProjectStatsTab templates', () => {
  it('lists each template with its workflows and last cost, linked to its Workflows tab', () => {
    const markup = render({
      cost_points: [],
      time_points: [],
      templates: [
        {
          name: 'feature impl',
          workflow_count: 2,
          last_cost: { kind: 'estimated', usd: 1.5, unknown_calls: 0 },
          in_repository: true,
        },
        {
          name: 'old',
          workflow_count: 1,
          last_cost: { kind: 'unknown', usd: null, unknown_calls: 0 },
          in_repository: false,
        },
      ],
    })

    expect(markup).toContain('href="/projects/3/templates/feature%20impl?tab=workflows"')
    expect(markup).toContain('2 workflows')
    expect(markup).toContain('$1.5000')
    expect(markup).toContain('1 workflow<')
    expect(markup).toContain('no longer in the repository')
    expect(markup.match(/no longer in the repository/g)).toHaveLength(1)
  })

  it('says so when no template has a workflow', () => {
    expect(render({ cost_points: [], time_points: [], templates: [] })).toContain(
      'No template has a workflow yet.',
    )
  })
})
