// Hand-written API rows for the component tests: a complete row with
// neutral values, overridden field by field.

import type { ProjectRow } from './bindings/ProjectRow'
import type { SessionDetail } from './bindings/SessionDetail'
import type { SessionRow } from './bindings/SessionRow'
import type { TemplateRow } from './bindings/TemplateRow'
import type { TerminalRow } from './bindings/TerminalRow'

export function projectRow(overrides: Partial<ProjectRow> = {}): ProjectRow {
  return {
    id: 1,
    root: '/Users/demo/code/my-app',
    session_count: 3,
    last_activity: '2026-01-01T10:00:00Z',
    cost: { kind: 'recorded', usd: 1.5 },
    declared: false,
    hidden: false,
    ...overrides,
  }
}

export function sessionRow(overrides: Partial<SessionRow> = {}): SessionRow {
  return {
    source: 'omp',
    session_id: 's1',
    cwd: '/Users/demo/code/my-app',
    started_at: '2026-01-01T10:00:00Z',
    ended_at: '2026-01-01T10:05:00Z',
    main_agent_model: 'demo-model',
    agent_count: 2,
    llm_calls: 4,
    usage: { input: 10, output: 5, cache_read: 0, cache_write: 0 },
    cost: { kind: 'recorded', usd: 0.25 },
    parse_issue_count: 0,
    project: { id: 1, root: '/Users/demo/code/my-app', worktree: null },
    launched: false,
    name: null,
    ...overrides,
  }
}

export function templateRow(overrides: Partial<TemplateRow> = {}): TemplateRow {
  return {
    name: 'feature',
    description: null,
    step_count: 3,
    errors: [],
    ...overrides,
  }
}

export function terminalRow(overrides: Partial<TerminalRow> = {}): TerminalRow {
  return {
    id: 't1',
    project_id: 1,
    source: 'omp',
    cwd: '/Users/demo/code/my-app',
    started_at: '2026-01-01T10:00:00Z',
    state: 'running',
    exit_code: null,
    current_session: null,
    previous_sessions: [],
    ...overrides,
  }
}

/** A session detail with one main agent, enough for the graph and the
 * detail panel's summary to render. */
export function sessionDetail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  return {
    session: {
      id: 's1',
      source: 'oh-my-pi',
      cwd: '/Users/demo/code/my-app',
      agents: [
        {
          id: 'main',
          parent_id: null,
          spawned_by_tool_call: null,
          agent_type: null,
          description: null,
          model: 'demo-model',
          provider: null,
          started_at: '2026-01-01T10:00:00Z',
          ended_at: '2026-01-01T10:05:00Z',
          llm_calls: 1,
          usage: { input: 10, output: 5, cache_read: 0, cache_write: 0 },
          recorded_cost: null,
          tool_calls: [],
          timeline: [],
        },
      ],
      issues: [],
    },
    project: { id: 1, root: '/Users/demo/code/my-app', worktree: null },
    launched: true,
    name: null,
    agent_costs: {},
    total_cost: { kind: 'recorded', usd: 0.25 },
    ...overrides,
  }
}
