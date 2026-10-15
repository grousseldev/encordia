import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { StepGraphNode } from '../lib/graph'
import { StepNodeSummary } from './StepNodeSummary'

function node(source: StepGraphNode['source']): StepGraphNode {
  return {
    id: 'spec',
    source,
    model: 'm',
    effort: 'high',
    skills: [],
    interactive: false,
    gate: false,
    forEach: null,
    parallel: false,
  }
}

describe('StepNodeSummary', () => {
  it("names the step's Source by its display name, then its effort", () => {
    const lines = [
      ['claude-code', 'Claude Code · high'],
      ['omp', 'oh-my-pi · high'],
      ['opencode', 'OpenCode · high'],
    ] as const

    for (const [source, line] of lines) {
      expect(renderToStaticMarkup(<StepNodeSummary data={node(source)} />)).toContain(line)
    }
  })
})
