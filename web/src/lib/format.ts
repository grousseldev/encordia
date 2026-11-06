// Pure formatting rules, kept identical to the CLI's text renderer
// (`crates/vibetrace/src/render.rs`, spec #46) so both views agree.

import type { Agent } from '../bindings/Agent'
import type { Cost } from '../bindings/Cost'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'

/** `$` + 4 decimals for a recorded cost, `~$` + 4 decimals for an estimate,
 * `$?` when unknown, followed by ` +?` when calls of a model the Price
 * history does not know are missing from the amount (ADR 0017; `$?` has no
 * amount to complete, like the CLI's). An agent missing from `agent_costs`
 * counts as unknown. */
export function formatCost(cost: Cost | undefined): string {
  if (cost === undefined || cost.kind === 'unknown' || cost.usd === null) {
    return '$?'
  }
  const prefix = cost.kind === 'recorded' ? '$' : '~$'
  const mark = cost.unknown_calls > 0 ? ' +?' : ''
  return `${prefix}${toFixedHalfEven(cost.usd, 4)}${mark}`
}

/** A part of `whole` (a step's, a model's, a token kind's share of it) in
 * `whole`'s kind, with no mark: the mark belongs to the whole. */
export function formatCostPart(whole: Cost, usd: number): string {
  return formatCost({ kind: whole.kind, usd, unknown_calls: 0 })
}

/** A bare amount, `$` and 4 decimals: the ticks of a chart's axis, which no
 * kind applies to. Every cost of a Workflow, step or period is a
 * [`formatCost`]. */
export function formatUsd(usd: number): string {
  return `$${toFixedHalfEven(usd, 4)}`
}

/** The sum of two costs, by the core's rule (`CostSum`): unknown when no
 * part is known, else estimated when any part is, else recorded; the
 * unknown calls add up. */
export function addCosts(a: Cost, b: Cost): Cost {
  if (a.kind === 'unknown' && b.kind === 'unknown') {
    return { kind: 'unknown', usd: null, unknown_calls: a.unknown_calls + b.unknown_calls }
  }
  return {
    kind: a.kind === 'estimated' || b.kind === 'estimated' ? 'estimated' : 'recorded',
    usd: (a.usd ?? 0) + (b.usd ?? 0),
    unknown_calls: a.unknown_calls + b.unknown_calls,
  }
}

/** A cost of nothing: what [`addCosts`] starts from. */
export const NO_COST: Cost = { kind: 'unknown', usd: null, unknown_calls: 0 }

/** Why `count` LLM calls are missing from `what` (`this cost`, `these
 * figures`): their model is one the Price history `serve` prices with does
 * not know (ADR 0018). */
export function unknownCallsText(count: number, what: string): string {
  return `${plural(count, 'LLM call')} of a model the price history does not know ${count === 1 ? 'is' : 'are'} missing from ${what}`
}

/** The tooltip of the `+?` mark: how many calls are missing from the cost.
 * `undefined` when the cost shows no mark. */
export function unknownCallsTitle(cost: Cost | undefined): string | undefined {
  if (cost === undefined || cost.kind === 'unknown' || cost.usd === null) return undefined
  if (cost.unknown_calls === 0) return undefined
  return unknownCallsText(cost.unknown_calls, 'this cost')
}

/** A fraction (`0..=1`) as a percentage with one decimal: `25.0%`. */
export function formatPercent(fraction: number): string {
  return `${toFixedHalfEven(fraction * 100, 1)}%`
}

/** A Cache hit rate (`0..=1`) as a percentage with one decimal; a dash when
 * there was nothing to divide (`null`). */
export function formatCacheHitRate(rate: number | null): string {
  return rate === null ? '—' : formatPercent(rate)
}

/** Compact token count: plain below 1 000, `12.3k` below 1 000 000, `1.2M`
 * above (`crates/vibetrace/src/render.rs`'s `compact`). */
export function formatTokens(total: number): string {
  if (total < 1_000) return `${total}`
  if (total < 1_000_000) return `${toFixedHalfEven(total / 1_000, 1)}k`
  return `${toFixedHalfEven(total / 1_000_000, 1)}M`
}

/** `value.toFixed(digits)`, except that an exact tie rounds to the even
 * digit, as Rust's `format!("{:.N}")` does (`toFixed` always rounds a tie
 * up): `1.25` gives `1.2`, like the CLI, not `1.3`. `toFixed(100)` is the
 * exact decimal expansion of the numbers shown here, so the tie test is
 * exact too. */
function toFixedHalfEven(value: number, digits: number): string {
  // ES2018 raised `toFixed`'s limit from 20 to 100 digits; the rule still
  // enforces the old one.
  // oxlint-disable-next-line oxc/number-arg-out-of-range
  const exact = value.toFixed(100)
  const kept = exact.slice(0, exact.indexOf('.') + 1 + digits)
  const isTie = /^50*$/.test(exact.slice(kept.length))
  const lastKeptDigit = Number(kept[kept.length - 1])
  return isTie && lastKeptDigit % 2 === 0 ? kept : value.toFixed(digits)
}

/** A timestamp (RFC 3339) in the browser's local time zone; `?` when
 * missing. */
export function formatTimestamp(value: string | null | undefined): string {
  return value ? new Date(value).toLocaleString() : '?'
}

/** `42s`, `3m07s`, `1h05m` from a start and an end timestamp (RFC 3339);
 * `?` when either is missing (`render.rs`'s `format_duration`). */
export function formatDuration(
  startedAt: string | null | undefined,
  endedAt: string | null | undefined,
): string {
  if (!startedAt || !endedAt) return '?'
  return formatDurationMs(new Date(endedAt).getTime() - new Date(startedAt).getTime())
}

/** The same format from a duration in milliseconds (seconds rounded
 * down); `?` when missing. */
export function formatDurationMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return '?'
  const seconds = Math.floor(ms / 1000)
  if (seconds < 60) return `${seconds}s`
  if (seconds < 3600) {
    return `${Math.floor(seconds / 60)}m${String(seconds % 60).padStart(2, '0')}s`
  }
  return `${Math.floor(seconds / 3600)}h${String(Math.floor((seconds % 3600) / 60)).padStart(2, '0')}m`
}

const HEX_ID = /^[0-9a-f-]+$/i

/** Shortens hex/UUID agent ids to their first 8 characters; other ids (oh-my-pi
 * dotted ids, OpenCode `ses_…` ids) are shown in full (CONTEXT.md, "Agent id";
 * `render.rs`'s `short_id`). */
export function formatAgentId(id: string): string {
  return id.length > 8 && HEX_ID.test(id) ? id.slice(0, 8) : id
}

/** A project's name: the last non-empty segment of its root (the root
 * itself when it has none, i.e. `/`); "No project" for the virtual
 * project, which has no root. */
export function formatProject(root: string | null): string {
  if (root === null) return 'No project'
  const segments = root.split('/').filter((segment) => segment.length > 0)
  return segments.length > 0 ? segments[segments.length - 1] : root
}

/** `1 step`, `2 steps`: a count and its noun, plural when not 1. */
export function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? '' : 's'}`
}

/** The front route of a project's page: its numeric id, or `none` for the
 * virtual "No project". */
export function projectPath(projectId: number | null): string {
  return `/projects/${projectId ?? 'none'}`
}

/** The front route of a project's template page (`name` is the template's
 * file stem). */
export function templatePath(projectId: number, name: string): string {
  return `${projectPath(projectId)}/templates/${encodeURIComponent(name)}`
}

/** The front route of a project's trigger page (`name` is the trigger's file
 * stem). */
export function triggerPath(projectId: number, name: string): string {
  return `${projectPath(projectId)}/triggers/${encodeURIComponent(name)}`
}

/** The front route of a Terminal's control screen. */
export function terminalPath(terminalId: string): string {
  return `/terminals/${encodeURIComponent(terminalId)}`
}

/** The front route of a Workflow's page. */
export function workflowPath(workflowId: number): string {
  return `/workflows/${workflowId}`
}

/** The front route of a Workflow's page with the step `stepId` selected
 * (`?step=`), and its item `itemId` when it is one of a repeated step
 * (`&item=`, spec #123). */
export function workflowStepPath(
  workflowId: number,
  stepId: string,
  itemId: string | null = null,
): string {
  const path = `${workflowPath(workflowId)}?step=${encodeURIComponent(stepId)}`
  return itemId === null ? path : `${path}&item=${encodeURIComponent(itemId)}`
}

/** What names the Workflow, its step and, for an item of a repeated step,
 * the item, on a session badge, the Terminals list and a Terminal's banner:
 * "Workflow <name> · step <id>[ · item <item>]". */
export function workflowLabel(workflow: SessionWorkflow): string {
  const label = `Workflow ${workflow.name} · step ${workflow.step_id}`
  return workflow.item_id === null ? label : `${label} · item ${workflow.item_id}`
}

/** The name the server gives a Workflow launched without one:
 * `<template> <YYYY-MM-DD HH:MM>` in local time (`workflows::default_name`). */
export function defaultWorkflowName(templateName: string, launchedAt: Date): string {
  const pad = (value: number) => String(value).padStart(2, '0')
  const date = `${launchedAt.getFullYear()}-${pad(launchedAt.getMonth() + 1)}-${pad(launchedAt.getDate())}`
  return `${templateName} ${date} ${pad(launchedAt.getHours())}:${pad(launchedAt.getMinutes())}`
}

/** The front route of a session's page. */
export function sessionPath(source: string, sessionId: string): string {
  return `/sessions/${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}`
}

/** description, else agent type, else the shortened agent id. */
export function agentLabel(agent: Pick<Agent, 'id' | 'description' | 'agent_type'>): string {
  return agent.description ?? agent.agent_type ?? formatAgentId(agent.id)
}
