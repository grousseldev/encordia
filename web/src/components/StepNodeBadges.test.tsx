import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { StepGraphNode } from '../lib/graph'
import { StepNodeBadges } from './StepNodeBadges'

function node(overrides: Partial<StepGraphNode> = {}): StepGraphNode {
  return {
    id: 'spec',
    source: 'omp',
    model: 'm',
    effort: 'high',
    skills: [],
    interactive: false,
    gate: false,
    forEach: null,
    parallel: false,
    ...overrides,
  }
}

describe('StepNodeBadges', () => {
  it('shows the interactive, gate and for_each badges', () => {
    const markup = renderToStaticMarkup(
      <StepNodeBadges data={node({ interactive: true, gate: true, forEach: 'tickets' })} />,
    )

    expect(markup).toContain('>interactive<')
    expect(markup).toContain('>gate<')
    expect(markup).toContain('× tickets')
  })

  it('shows the parallel badge of a parallel step only', () => {
    const parallel = renderToStaticMarkup(
      <StepNodeBadges data={node({ forEach: 'tickets', parallel: true })} />,
    )

    expect(parallel).toContain('>parallel<')
    expect(renderToStaticMarkup(<StepNodeBadges data={node({ forEach: 'tickets' })} />)).not.toContain(
      'parallel',
    )
  })

  it('shows the taken over badge of a taken-over step only', () => {
    expect(renderToStaticMarkup(<StepNodeBadges data={node({ takenOver: true })} />)).toContain(
      '>taken over<',
    )
    expect(renderToStaticMarkup(<StepNodeBadges data={node({ takenOver: false })} />)).not.toContain(
      'taken over',
    )
    expect(renderToStaticMarkup(<StepNodeBadges data={node()} />)).not.toContain('taken over')
  })

  it('shows a warning badge with the text as its title, only when the node has a Step warning', () => {
    const warned = renderToStaticMarkup(
      <StepNodeBadges data={node({ warning: 'ran with <the> default' })} />,
    )
    expect(warned).toContain('>warning<')
    expect(warned).toContain('title="ran with &lt;the&gt; default"')

    for (const warning of [null, undefined]) {
      expect(renderToStaticMarkup(<StepNodeBadges data={node({ warning })} />)).not.toContain(
        'warning',
      )
    }
  })

  it("says how an item node's item was merged, with the full commit in the title", () => {
    const merged = renderToStaticMarkup(
      <StepNodeBadges data={node({ merge: { state: 'merged', commit: 'abcdef1234567890' } })} />,
    )
    expect(merged).toContain('>merged<')
    expect(merged).toContain('abcdef1234567890')

    const nothing = renderToStaticMarkup(<StepNodeBadges data={node({ merge: { state: 'nothing' } })} />)
    expect(nothing).toContain('>nothing to merge<')

    for (const merge of [null, undefined]) {
      expect(renderToStaticMarkup(<StepNodeBadges data={node({ merge })} />)).not.toContain('merge')
    }
  })

  it('shows the resolving and resolved conflict badges for running and resolved only, next to the merge badges', () => {
    const merge = { state: 'merged', commit: 'abcdef1234567890' } as const

    const running = renderToStaticMarkup(<StepNodeBadges data={node({ conflict: 'running' })} />)
    expect(running).toContain('>resolving conflict<')
    expect(running).not.toContain('conflict resolved')

    const resolved = renderToStaticMarkup(<StepNodeBadges data={node({ conflict: 'resolved', merge })} />)
    expect(resolved).toContain('>conflict resolved<')
    expect(resolved).toContain('>merged<')
    expect(resolved).not.toContain('resolving conflict')

    for (const conflict of ['failed', 'stopped', null, undefined] as const) {
      const markup = renderToStaticMarkup(<StepNodeBadges data={node({ conflict })} />)
      expect(markup).not.toContain('resolving conflict')
      expect(markup).not.toContain('conflict resolved')
    }
  })
})
