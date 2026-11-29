// Hand-written API rows for the component tests: a complete row with
// neutral values, overridden field by field; and the markup readers several
// tests share.

import type { DirectoryDiff } from "./bindings/DirectoryDiff";
import type { FileDiff } from "./bindings/FileDiff";
import type { InProgressWorkflowRow } from "./bindings/InProgressWorkflowRow";
import type { ProjectRow } from "./bindings/ProjectRow";
import type { RepositoryStatus } from "./bindings/RepositoryStatus";
import type { SessionDetail } from "./bindings/SessionDetail";
import type { SessionRow } from "./bindings/SessionRow";
import type { StartPoint } from "./bindings/StartPoint";
import type { Step } from "./bindings/Step";
import type { StepDiff } from "./bindings/StepDiff";
import type { SubscriptionLimit } from "./bindings/SubscriptionLimit";
import type { SubscriptionRow } from "./bindings/SubscriptionRow";
import type { TemplateRow } from "./bindings/TemplateRow";
import type { TemplateWorkflowRow } from "./bindings/TemplateWorkflowRow";
import type { TerminalRow } from "./bindings/TerminalRow";
import type { Firing } from "./bindings/Firing";
import type { PendingOccurrence } from "./bindings/PendingOccurrence";
import type { TriggerDetail } from "./bindings/TriggerDetail";
import type { TriggerPause } from "./bindings/TriggerPause";
import type { TriggerRow } from "./bindings/TriggerRow";
import type { TriggerText } from "./bindings/TriggerText";
import type { WorkflowTriggerLink } from "./bindings/WorkflowTriggerLink";
import type { UnitStats } from "./bindings/UnitStats";
import type { WorkflowDetail } from "./bindings/WorkflowDetail";
import type { WorkflowItemRow } from "./bindings/WorkflowItemRow";
import type { WorkflowRow } from "./bindings/WorkflowRow";
import type { WorkflowStats } from "./bindings/WorkflowStats";
import type { WorkflowStepRow } from "./bindings/WorkflowStepRow";

export function projectRow(overrides: Partial<ProjectRow> = {}): ProjectRow {
  return {
    id: 1,
    root: "/Users/demo/code/my-app",
    session_count: 3,
    last_activity: "2026-01-01T10:00:00Z",
    cost: { kind: "recorded", usd: 1.5, unknown_calls: 0 },
    declared: false,
    hidden: false,
    ...overrides,
  };
}

export function sessionRow(overrides: Partial<SessionRow> = {}): SessionRow {
  return {
    source: "omp",
    session_id: "s1",
    cwd: "/Users/demo/code/my-app",
    started_at: "2026-01-01T10:00:00Z",
    ended_at: "2026-01-01T10:05:00Z",
    main_agent_model: "demo-model",
    main_agent_provider: null,
    agent_count: 2,
    llm_calls: 4,
    usage: { input: 10, output: 5, cache_read: 0, cache_write: 0 },
    cost: { kind: "recorded", usd: 0.25, unknown_calls: 0 },
    parse_issue_count: 0,
    project: { id: 1, root: "/Users/demo/code/my-app", worktree: null },
    launched: false,
    name: null,
    workflow: null,
    trigger_check: null,
    ...overrides,
  };
}

export function templateRow(overrides: Partial<TemplateRow> = {}): TemplateRow {
  return {
    name: "feature",
    description: null,
    step_count: 3,
    errors: [],
    warnings: [],
    ...overrides,
  };
}

export function templateStep(
  overrides: Partial<Step> & Pick<Step, "id">,
): Step {
  return {
    source: "omp",
    model: "some-model",
    effort: "high",
    interactive: false,
    gate: false,
    skills: [],
    needs: [],
    for_each: null,
    parallel: false,
    input: null,
    prompt: "Do the thing.",
    deliverable: null,
    permissions: "default",
    deliverables_from: [],
    ...overrides,
  };
}

export function terminalRow(overrides: Partial<TerminalRow> = {}): TerminalRow {
  return {
    id: "t1",
    project_id: 1,
    source: "omp",
    cwd: "/Users/demo/code/my-app",
    started_at: "2026-01-01T10:00:00Z",
    state: "running",
    exit_code: null,
    current_session: null,
    previous_sessions: [],
    workflow: null,
    ...overrides,
  };
}

/** A running Workflow of the Home's "Workflows in progress" block, with no
 * step named yet, overridden field by field. */
export function inProgressWorkflowRow(
  overrides: Partial<InProgressWorkflowRow> = {},
): InProgressWorkflowRow {
  return {
    id: 1,
    name: "feature 2026-01-01 10:00",
    template_name: "feature",
    status: "running",
    project: { id: 12, name: "my-app" },
    started_at: "2026-01-01T10:00:00Z",
    waiting: [],
    running: [],
    stopped: null,
    elapsed_ms: 3_600_000,
    cost: { kind: "estimated", usd: 0.5, unknown_calls: 0 },
    ...overrides,
  };
}

/** A tracked Claude Code line with one current 5-hour window. */
export function subscriptionRow(
  overrides: Partial<SubscriptionRow> = {},
): SubscriptionRow {
  return {
    source: "claude-code",
    tracked: true,
    channel: "cache",
    account: {
      email: "dev@example.com",
      organization_name: "Example Org",
      organization_type: "claude_max",
    },
    measured_at: "2026-10-30T09:00:00Z",
    limits: [subscriptionLimit()],
    unavailable: null,
    ...overrides,
  };
}

/** A current 5-hour window used at 25 %. */
export function subscriptionLimit(
  overrides: Partial<SubscriptionLimit> = {},
): SubscriptionLimit {
  return {
    id: "five_hour",
    label: "5-hour window",
    kind: "window",
    used_fraction: 0.25,
    resets_at: "2026-10-30T12:00:00Z",
    used_amount: null,
    limit_amount: null,
    currency: null,
    state: "current",
    ...overrides,
  };
}

export function workflowRow(overrides: Partial<WorkflowRow> = {}): WorkflowRow {
  return {
    id: 1,
    name: "feature 2026-01-01 10:00",
    template_name: "feature",
    status: "running",
    started_at: "2026-01-01T10:00:00Z",
    ended_at: null,
    start: null,
    trigger: null,
    ...overrides,
  };
}

/** A pending step row of an autonomous step, overridden field by field
 * (the step's own fields through `step`). */
export function workflowStepRow(
  overrides: Partial<Omit<WorkflowStepRow, "step">> & {
    step?: Partial<WorkflowStepRow["step"]>;
  } = {},
): WorkflowStepRow {
  const { step, ...row } = overrides;
  return {
    step: templateStep({
      id: "spec",
      model: "demo-model",
      prompt: "Write the spec.",
      ...step,
    }),
    status: "pending",
    input: null,
    waiting_for: null,
    in_step_terminal: false,
    can_take_over: false,
    can_retry: false,
    session: null,
    deliverable: null,
    failure: null,
    started_at: null,
    ended_at: null,
    taken_over_at: null,
    warning: null,
    terminal: null,
    items: null,
    stats: null,
    earlier_sessions: [],
    ...row,
  };
}

/** The Step cost figures of a unit that cost `$0.50` over two models, overridden
 * field by field. */
export function unitStats(overrides: Partial<UnitStats> = {}): UnitStats {
  return {
    cost: { kind: "estimated", usd: 0.5, unknown_calls: 0 },
    by_model: [
      {
        model: "claude-opus-5-5",
        provider: "anthropic",
        llm_calls: 3,
        usage: {
          input: 1_000,
          output: 200,
          cache_read: 3_000,
          cache_write: 40,
        },
        cost: { kind: "estimated", usd: 0.4, unknown_calls: 0 },
      },
      {
        model: "claude-sonnet-5",
        provider: "anthropic",
        llm_calls: 2,
        usage: { input: 500, output: 100, cache_read: 1_000, cache_write: 10 },
        cost: { kind: "estimated", usd: 0.1, unknown_calls: 0 },
      },
    ],
    cost_by_kind: {
      input: 0.1,
      output: 0.25,
      cache_read: 0.05,
      cache_write: 0.1,
      unsplit: 0,
    },
    cache_hit_rate: 0.75,
    peak_context: 210_000,
    elapsed_ms: 3_600_000,
    active_ms: 1_800_000,
    waiting: {
      gate_ms: 0,
      user_ms: 0,
      queue_ms: 0,
      stopped_ms: 0,
      other_ms: 1_800_000,
      not_recorded_ms: 0,
    },
    rework_cost: { kind: "estimated", usd: 0.1, unknown_calls: 0 },
    failures: 0,
    retries: 0,
    takeovers: 0,
    gate_refusals: 0,
    conflict_resolutions: 0,
    cache_rewrites: {
      count: 0,
      tokens: 0,
      cost: { kind: "unknown", usd: null, unknown_calls: 0 },
      by_cause: (["user", "tool", "expired", "unknown"] as const).map(
        (cause) => ({
          cause,
          count: 0,
          tokens: 0,
          cost: { kind: "unknown", usd: null, unknown_calls: 0 },
        }),
      ),
      by_tool: [],
    },
    by_agent_kind: [
      {
        kind: "Main agent",
        model: "m",
        agents: 1,
        llm_calls: 1,
        avg_context: 1000,
        cost: { kind: "recorded", usd: 0.5, unknown_calls: 0 },
        share: 1,
        cache_rewrites: 0,
      },
    ],
    ...overrides,
  };
}

/** A done Workflow of a template's series with one step `plan` that cost
 * `$0.50`, overridden field by field. */
export function templateWorkflowRow(
  overrides: Partial<TemplateWorkflowRow> = {},
): TemplateWorkflowRow {
  const stats = unitStats();
  return {
    id: 1,
    name: "Run",
    status: "done",
    started_at: "2026-10-01T08:00:00Z",
    ended_at: "2026-10-01T09:00:00Z",
    template_changed: false,
    cost: stats.cost,
    cost_by_kind: stats.cost_by_kind,
    by_model: stats.by_model,
    rework_cost: stats.rework_cost,
    elapsed_ms: stats.elapsed_ms,
    active_ms: stats.active_ms,
    waiting: stats.waiting,
    steps: [{ id: "plan", status: "done", stats, items: null }],
    ...overrides,
  };
}

/** A pending item of a repeated step, overridden field by field. */
export function workflowItemRow(
  overrides: Partial<WorkflowItemRow> = {},
): WorkflowItemRow {
  return {
    id: "t1",
    needs: [],
    prompt: "Do the first ticket.",
    status: "pending",
    waiting_for: null,
    in_step_terminal: false,
    can_take_over: false,
    can_retry: false,
    session: null,
    deliverable: null,
    failure: null,
    started_at: null,
    ended_at: null,
    taken_over_at: null,
    warning: null,
    terminal: null,
    worktree: null,
    branch: null,
    merge: null,
    conflict_resolution: null,
    stats: null,
    earlier_sessions: [],
    ...overrides,
  };
}

/** The figures of a Workflow in progress: it cost `$0.50`, waited half of
 * its hour for no recorded cause but "other", overridden field by field. */
export function workflowStats(
  overrides: Partial<WorkflowStats> = {},
): WorkflowStats {
  return {
    cost: { kind: "estimated", usd: 0.5, unknown_calls: 0 },
    rework_cost: { kind: "estimated", usd: 0.1, unknown_calls: 0 },
    elapsed_ms: 3_600_000,
    active_ms: 1_800_000,
    waiting: {
      gate_ms: 0,
      user_ms: 0,
      queue_ms: 0,
      stopped_ms: 0,
      other_ms: 1_800_000,
      not_recorded_ms: 0,
    },
    ...overrides,
  };
}

export function workflowDetail(
  overrides: Partial<WorkflowDetail> = {},
): WorkflowDetail {
  return {
    id: 1,
    name: "feature 2026-01-01 10:00",
    project_id: 1,
    template_name: "feature",
    cwd: "/Users/demo/code/my-app",
    status: "running",
    stop_reason: null,
    started_at: "2026-01-01T10:00:00Z",
    ended_at: null,
    cancelled_at: null,
    start: null,
    trigger: null,
    inputs: [],
    stats: workflowStats(),
    steps: [workflowStepRow()],
    ...overrides,
  };
}

/** A session detail with one main agent, enough for the graph and the
 * detail panel's summary to render. */
export function sessionDetail(
  overrides: Partial<SessionDetail> = {},
): SessionDetail {
  return {
    session: {
      id: "s1",
      source: "oh-my-pi",
      cwd: "/Users/demo/code/my-app",
      agents: [
        {
          id: "main",
          parent_id: null,
          spawned_by_tool_call: null,
          agent_type: null,
          description: null,
          model: "demo-model",
          provider: null,
          started_at: "2026-01-01T10:00:00Z",
          ended_at: "2026-01-01T10:05:00Z",
          llm_calls: 1,
          usage: { input: 10, output: 5, cache_read: 0, cache_write: 0 },
          recorded_cost: null,
          context: null,
          turn: null,
          calls: [],
          tool_calls: [],
          timeline: [],
        },
      ],
      issues: [],
    },
    project: { id: 1, root: "/Users/demo/code/my-app", worktree: null },
    launched: true,
    name: null,
    workflow: null,
    trigger_check: null,
    deliverable: null,
    agent_costs: {},
    agent_context_windows: {},
    agent_stats: {},
    total_cost: { kind: "recorded", usd: 0.25, unknown_calls: 0 },
    ...overrides,
  };
}

/** A session detail with a main agent and a subagent that ends after it
 * (10:00 to 10:07:30): its Usage fields are their sum. */
export function twoAgentDetail({
  cost = 0.5,
  mainInput = 1_000,
} = {}): SessionDetail {
  const detail = sessionDetail({
    total_cost: { kind: "estimated", usd: cost, unknown_calls: 0 },
  });
  const main = detail.session.agents[0];
  detail.session.agents = [
    {
      ...main,
      usage: {
        input: mainInput,
        output: 200,
        cache_read: 3_000,
        cache_write: 40,
      },
      llm_calls: 3,
    },
    {
      ...main,
      id: "sub",
      parent_id: "main",
      started_at: "2026-01-01T10:01:00Z",
      ended_at: "2026-01-01T10:07:30Z",
      usage: { input: 500, output: 100, cache_read: 1_000, cache_write: 10 },
      llm_calls: 2,
    },
  ];
  return detail;
}

/** The value a `<dl>` in `markup` shows next to `label`. */
export function fieldValue(markup: string, label: string): string {
  const match = new RegExp(`<dt[^>]*>${label}</dt><dd>([^<]*)</dd>`).exec(
    markup,
  );
  if (match === null) throw new Error(`no field ${label} in ${markup}`);
  return match[1];
}

/** A modified file of a Step diff, overridden field by field. */
export function fileDiff(overrides: Partial<FileDiff> = {}): FileDiff {
  return {
    path: "src/lib.rs",
    old_path: null,
    status: "modified",
    new_blob: "bf2a3c1",
    binary: false,
    additions: 1,
    deletions: 1,
    patch: "@@ -1 +1 @@\n-old line\n+new line\n",
    ...overrides,
  };
}

/** A live Step diff of the given files, its totals their sums. */
export function stepDiff(
  overrides: Partial<StepDiff> = {},
  files: FileDiff[] = [fileDiff()],
): StepDiff {
  return {
    state: "live",
    reason: null,
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
    overlaps: [],
    ...overrides,
  };
}

/** A Directory diff against `HEAD` of the given files, its totals their sums. */
export function directoryDiff(
  overrides: Partial<DirectoryDiff> = {},
  files: FileDiff[] = [fileDiff()],
): DirectoryDiff {
  return {
    directory: "/Users/demo/code/my-app",
    base: {
      kind: "head",
      ref: "HEAD",
      commit: "0123456789abcdef0123456789abcdef01234567",
    },
    available_bases: ["head"],
    branch_unavailable: "the Branch base is not available yet",
    reason: null,
    untracked: [],
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
    ...overrides,
  };
}

/** A clean, available directory on a branch, overridden field by field. */
export function repositoryStatus(
  overrides: Partial<RepositoryStatus> = {},
): RepositoryStatus {
  return {
    name: "my-app",
    path: "/Users/demo/code/my-app",
    state: "available",
    reason: null,
    head: { branch: "main", sha: "0123456789abcdef0123456789abcdef01234567" },
    upstream: null,
    default_branch: null,
    files: [],
    operation: null,
    last_commit: {
      sha: "0123456789abcdef0123456789abcdef01234567",
      subject: "initial commit",
    },
    ...overrides,
  };
}

/** A clean start point on a short ref, overridden field by field. */
export function startPoint(overrides: Partial<StartPoint> = {}): StartPoint {
  return {
    ref: "origin/main",
    commit: "0123456789abcdef0123456789abcdef01234567",
    clean: true,
    reason: null,
    ...overrides,
  };
}

/** The instant the trigger tests treat as now: noon, local time, 2 January 2026. */
export const TRIGGER_NOW = localInstant(2, 12, 0);

/** An RFC 3339 instant from a local day of January 2026, hour and minute:
 * the web shows times in the browser's zone, so a test builds them in it. */
export function localInstant(
  day: number,
  hour: number,
  minute: number,
): string {
  return new Date(2026, 0, day, hour, minute).toISOString();
}

/** An armed cron trigger of the `deps` template, overridden field by field. */
export function triggerRow(overrides: Partial<TriggerRow> = {}): TriggerRow {
  return {
    name: "nightly",
    description: "Update the dependencies every night",
    kind: "cron",
    template: "deps",
    state: "unarmed",
    errors: [],
    baseline_check: false,
    manual_only: false,
    latest_failure: null,
    last_check: null,
    checking_since: null,
    next_due: null,
    manual_check: null,
    ...overrides,
  };
}

/** A text of a first Arming: added, so its whole content is the diff. */
export function triggerText(overrides: Partial<TriggerText> = {}): TriggerText {
  return {
    role: "trigger",
    path: ".encordia/triggers/nightly.yaml",
    current: "version: 1\n",
    armed: null,
    diff: fileDiff({
      path: ".encordia/triggers/nightly.yaml",
      status: "added",
      additions: 1,
      deletions: 0,
      patch: "@@ -0,0 +1 @@\n+version: 1\n",
    }),
    ...overrides,
  };
}

/** The detail of an unarmed trigger with one text, overridden field by field. */
export function triggerDetail(
  overrides: Partial<TriggerDetail> = {},
): TriggerDetail {
  return {
    ...triggerRow(),
    texts: [triggerText()],
    fingerprint: "0a1b2c3d4e5f6071",
    armed_at: null,
    place: null,
    missed: [],
    firings: [],
    pending: [],
    failures: [],
    check_sessions: [],
    check_cost: null,
    ...overrides,
  };
}

/** A launched Firing of a cron trigger, overridden field by field. */
export function firing(overrides: Partial<Firing> = {}): Firing {
  return {
    id: 1,
    at: "2026-01-02T03:00:00Z",
    key: "2026-01-02T03:00:00+01:00",
    subject: null,
    values: {},
    outcome: "launched",
    reason: null,
    workflow_id: 7,
    lapsed: false,
    manual: false,
    ...overrides,
  };
}

/** A pending Occurrence of a Subject, overridden field by field. */
export function pendingOccurrence(
  overrides: Partial<PendingOccurrence> = {},
): PendingOccurrence {
  return {
    key: "late",
    subject: "5",
    values: {},
    found_at: "2026-01-02T04:00:00Z",
    ...overrides,
  };
}

/** The link of a Workflow launched by the `nightly` trigger. */
export function workflowTriggerLink(
  overrides: Partial<WorkflowTriggerLink> = {},
): WorkflowTriggerLink {
  return {
    name: "nightly",
    key: "2026-01-02T03:00:00+01:00",
    subject: null,
    firing_id: 1,
    ...overrides,
  };
}

/** The Trigger pause: off unless the overrides say otherwise. */
export function triggerPause(
  overrides: Partial<TriggerPause> = {},
): TriggerPause {
  return { paused: false, since: null, ...overrides };
}
