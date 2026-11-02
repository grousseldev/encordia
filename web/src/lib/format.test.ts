import { describe, expect, it } from 'vitest'
import {
  addCosts,
  agentLabel,
  formatAgentId,
  formatCacheHitRate,
  formatCost,
  formatDuration,
  formatDurationMs,
  formatPercent,
  formatProject,
  projectPath,
  terminalPath,
  formatTokens,
  defaultWorkflowName,
  workflowLabel,
  workflowPath,
  workflowStepPath,
  unknownCallsTitle,
} from './format'

describe('formatCost', () => {
  it('prefixes a recorded cost with $ and keeps 4 decimals', () => {
    expect(formatCost({ kind: 'recorded', usd: 12.345678, unknown_calls: 0 })).toBe('$12.3457')
  })

  it('prefixes an estimated cost with ~$', () => {
    expect(formatCost({ kind: 'estimated', usd: 0.5, unknown_calls: 0 })).toBe('~$0.5000')
  })

  it('renders an unknown cost as $?', () => {
    expect(formatCost({ kind: 'unknown', usd: null, unknown_calls: 0 })).toBe('$?')
  })

  it('renders a missing agent_costs entry as $?', () => {
    expect(formatCost(undefined)).toBe('$?')
  })

  it('rounds an exact tie to the even digit, like the CLI', () => {
    expect(formatCost({ kind: 'recorded', usd: 0.03125, unknown_calls: 0 })).toBe('$0.0312')
    expect(formatCost({ kind: 'estimated', usd: 0.09375, unknown_calls: 0 })).toBe('~$0.0938')
  })
})

describe('the +? mark of a cost with unknown calls', () => {
  it('follows the amount of a recorded or estimated cost, like the CLI', () => {
    expect(formatCost({ kind: 'recorded', usd: 1.5, unknown_calls: 2 })).toBe('$1.5000 +?')
    expect(formatCost({ kind: 'estimated', usd: 0.5, unknown_calls: 1 })).toBe('~$0.5000 +?')
  })

  it('is left out of an unknown cost, which has no amount to complete', () => {
    expect(formatCost({ kind: 'unknown', usd: null, unknown_calls: 3 })).toBe('$?')
  })

  it('has a tooltip giving the number of unknown calls', () => {
    expect(unknownCallsTitle({ kind: 'estimated', usd: 0.5, unknown_calls: 1 })).toBe(
      '1 LLM call of a model the price history does not know is missing from this cost',
    )
    expect(unknownCallsTitle({ kind: 'estimated', usd: 0.5, unknown_calls: 4 })).toBe(
      '4 LLM calls of a model the price history does not know are missing from this cost',
    )
  })

  it('has no tooltip when every call is priced', () => {
    expect(unknownCallsTitle({ kind: 'recorded', usd: 1, unknown_calls: 0 })).toBeUndefined()
    expect(unknownCallsTitle(undefined)).toBeUndefined()
  })
})

describe('addCosts', () => {
  const recorded = { kind: 'recorded' as const, usd: 1, unknown_calls: 0 }
  const estimated = { kind: 'estimated' as const, usd: 0.5, unknown_calls: 1 }
  const unknown = { kind: 'unknown' as const, usd: null, unknown_calls: 2 }

  it('is estimated as soon as one part is, and adds the unknown calls', () => {
    expect(addCosts(recorded, estimated)).toEqual({ kind: 'estimated', usd: 1.5, unknown_calls: 1 })
  })

  it('keeps the known part of a sum with an unknown one, never counting it as zero silently', () => {
    expect(addCosts(recorded, unknown)).toEqual({ kind: 'recorded', usd: 1, unknown_calls: 2 })
  })

  it('is unknown when no part is known', () => {
    expect(addCosts(unknown, unknown)).toEqual({ kind: 'unknown', usd: null, unknown_calls: 4 })
  })
})

describe('formatPercent', () => {
  it('shows a fraction as a percentage with one decimal and no space', () => {
    expect(formatPercent(0.25)).toBe('25.0%')
    expect(formatPercent(0.87654)).toBe('87.7%')
    expect(formatPercent(0.0004)).toBe('0.0%')
    expect(formatPercent(1)).toBe('100.0%')
  })
})

describe('formatCacheHitRate', () => {
  it('shows a percentage with one decimal', () => {
    expect(formatCacheHitRate(0.75)).toBe('75.0%')
    expect(formatCacheHitRate(0.87654)).toBe('87.7%')
    expect(formatCacheHitRate(0)).toBe('0.0%')
    expect(formatCacheHitRate(1)).toBe('100.0%')
  })

  it('shows a dash when there is nothing to divide (null)', () => {
    expect(formatCacheHitRate(null)).toBe('—')
  })
})

describe('formatTokens', () => {
  it('shows a plain count below 1 000', () => {
    expect(formatTokens(999)).toBe('999')
  })

  it('switches to a compact k form at the 1 000 boundary', () => {
    expect(formatTokens(1_000)).toBe('1.0k')
    expect(formatTokens(12_345)).toBe('12.3k')
  })

  it('switches to a compact M form at the 1 000 000 boundary', () => {
    expect(formatTokens(1_000_000)).toBe('1.0M')
    expect(formatTokens(1_200_000)).toBe('1.2M')
  })

  it('rounds an exact tie to the even digit, like the CLI', () => {
    expect(formatTokens(1_250)).toBe('1.2k')
    expect(formatTokens(1_750)).toBe('1.8k')
    expect(formatTokens(1_250_000)).toBe('1.2M')
  })
})

describe('formatDuration', () => {
  it('renders seconds under a minute', () => {
    expect(formatDuration('2026-01-01T00:00:00Z', '2026-01-01T00:00:42Z')).toBe('42s')
  })

  it('renders minutes and seconds under an hour', () => {
    expect(formatDuration('2026-01-01T00:00:00Z', '2026-01-01T00:03:07Z')).toBe('3m07s')
  })

  it('renders hours and minutes over an hour', () => {
    expect(formatDuration('2026-01-01T00:00:00Z', '2026-01-01T01:05:00Z')).toBe('1h05m')
  })

  it('renders ? when the end is missing', () => {
    expect(formatDuration('2026-01-01T00:00:00Z', null)).toBe('?')
  })

  it('renders ? when the start is missing', () => {
    expect(formatDuration(null, '2026-01-01T00:00:00Z')).toBe('?')
  })
})

describe('formatDurationMs', () => {
  it('renders a duration in milliseconds like formatDuration, seconds rounded down', () => {
    expect(formatDurationMs(42_999)).toBe('42s')
    expect(formatDurationMs(187_000)).toBe('3m07s')
    expect(formatDurationMs(3_900_000)).toBe('1h05m')
    expect(formatDurationMs(0)).toBe('0s')
  })

  it('renders ? when the duration is missing', () => {
    expect(formatDurationMs(null)).toBe('?')
    expect(formatDurationMs(undefined)).toBe('?')
  })
})

describe('formatAgentId', () => {
  it('shortens a UUID to its first 8 characters', () => {
    expect(formatAgentId('01a0d900-1a2b-7000-8000-0a0b0c0d0e0f')).toBe('01a0d900')
  })

  it('shortens a plain hex id to its first 8 characters', () => {
    expect(formatAgentId('a1b2c3d4e5f6')).toBe('a1b2c3d4')
  })

  it('keeps a dotted oh-my-pi id in full', () => {
    expect(formatAgentId('DemoSubagent.NestedChild')).toBe('DemoSubagent.NestedChild')
  })

  it('keeps an OpenCode ses_… id in full', () => {
    expect(formatAgentId('ses_2a1f9c0d4e7bAbCdEfGhIjKlMn')).toBe('ses_2a1f9c0d4e7bAbCdEfGhIjKlMn')
  })

  it('keeps an id of 8 characters or fewer in full', () => {
    expect(formatAgentId('a1b2c3d4')).toBe('a1b2c3d4')
    expect(formatAgentId('abc')).toBe('abc')
  })
})

describe('formatProject', () => {
  it('takes the last segment of a project root', () => {
    expect(formatProject('/Users/demo/code/my-app')).toBe('my-app')
  })

  it('ignores a trailing slash', () => {
    expect(formatProject('/Users/demo/code/my-app/')).toBe('my-app')
  })

  it('names the virtual project "No project" when there is no root', () => {
    expect(formatProject(null)).toBe('No project')
  })

  it('keeps a root with no segment as it is', () => {
    expect(formatProject('/')).toBe('/')
  })
})

describe('projectPath', () => {
  it('routes a project to its numeric id', () => {
    expect(projectPath(12)).toBe('/projects/12')
  })

  it('routes the virtual "No project" to none', () => {
    expect(projectPath(null)).toBe('/projects/none')
  })
})

describe('agentLabel', () => {
  it('prefers the description', () => {
    expect(
      agentLabel({ id: 'a1b2c3d4', description: 'Fix the flaky test', agent_type: 'Explore' }),
    ).toBe('Fix the flaky test')
  })

  it('falls back to the agent type when there is no description', () => {
    expect(agentLabel({ id: 'a1b2c3d4', description: null, agent_type: 'Explore' })).toBe(
      'Explore',
    )
  })

  it('falls back to the shortened agent id when there is neither', () => {
    expect(
      agentLabel({ id: '01a0d900-1a2b-7000-8000-0a0b0c0d0e0f', description: null, agent_type: null }),
    ).toBe('01a0d900')
  })
})

describe('terminalPath', () => {
  it("is the Terminal's control screen route, the id percent-encoded", () => {
    expect(terminalPath('3f2a')).toBe('/terminals/3f2a')
    expect(terminalPath('a/b')).toBe('/terminals/a%2Fb')
  })
})

describe('workflowPath', () => {
  it('routes to the Workflow page by numeric id', () => {
    expect(workflowPath(42)).toBe('/workflows/42')
  })
})

describe('workflowStepPath', () => {
  it('routes to the Workflow page with the step selected, the id percent-encoded', () => {
    expect(workflowStepPath(42, 'implement')).toBe('/workflows/42?step=implement')
    expect(workflowStepPath(42, 'a b&c')).toBe('/workflows/42?step=a%20b%26c')
  })

  it('selects an item of a repeated step with &item=', () => {
    expect(workflowStepPath(42, 'implement', 't42')).toBe('/workflows/42?step=implement&item=t42')
    expect(workflowStepPath(42, 'implement', null)).toBe('/workflows/42?step=implement')
    expect(workflowStepPath(42, 'a', 'b c&d')).toBe('/workflows/42?step=a&item=b%20c%26d')
  })
})

describe('workflowLabel', () => {
  it('names the Workflow and the step, and the item when the link has one', () => {
    const link = { id: 7, name: 'Release run', step_id: 'implement', item_id: null }

    expect(workflowLabel(link)).toBe('Workflow Release run · step implement')
    expect(workflowLabel({ ...link, item_id: 't42' })).toBe(
      'Workflow Release run · step implement · item t42',
    )
  })
})

describe('defaultWorkflowName', () => {
  it('is the template name and the local date and time, to the minute, as the server generates it', () => {
    const launchedAt = new Date(2026, 0, 5, 9, 7, 59)

    expect(defaultWorkflowName('feature', launchedAt)).toBe('feature 2026-01-05 09:07')
  })
})
