// The Step cost of a step or item in its Usage tab (milestone 7a, spec #214,
// ADR 0017): what the unit cost over every session it ran, earlier ones and
// subagents included, with its Cache hit rate, the cost by model and by
// token kind and, for a repeated step, the detail per item. Its time
// (milestone 7b, ADR 0019) is there too: Elapsed time (up to now for a unit
// that has not ended, as of the last read), Active time and Waiting time by
// cause, then its Rework cost and its counters of failures, Retries,
// Takeovers and gate refusals (`null` figures of a Workflow launched before
// 7b read "not recorded"). All figures come from `UnitStats`, which the API
// computes; nothing is priced or measured here. The Cache rewrites block
// (milestone 7d, spec #504) is the last before the detail per item.

import type { StepStatus } from "../bindings/StepStatus";
import type { UnitStats } from "../bindings/UnitStats";
import {
  NO_CACHE_REWRITE,
  REWRITE_CAUSE_LABELS,
  causeRows,
  formatRewriteCount,
  toolRows,
} from "../lib/cacheRewrites";
import {
  formatAvgContext,
  formatKindModel,
  formatShare,
} from "../lib/agentKinds";
import { KIND_SERIES } from "../lib/costSeries";
import {
  formatCacheHitRate,
  formatCostPart,
  formatDurationMs,
  formatTokens,
} from "../lib/format";
import { NOT_RECORDED, WAITING_CAUSES, waitingMs } from "../lib/waiting";
import { CostText } from "./CostText";
import { UsageField } from "./SessionUsage";

/** An item of a repeated step, with the figures it has (`null` until it
 * first starts: it then has no row). */
export interface StepCostItem {
  id: string;
  status: StepStatus;
  stats: UnitStats | null;
}

export interface StepCostProps {
  stats: UnitStats;
  /** The items of a repeated step, for the detail per item; omitted for a
   * step that does not repeat and for an item. */
  items?: StepCostItem[];
}

/** The token kinds of the Step cost, labelled as fields. */
const KINDS = KIND_SERIES.map(
  ({ key, label }) => [key, `${label} cost`] as const,
);

export function StepCost({ stats, items = [] }: StepCostProps) {
  const started = items.filter((item) => item.stats !== null);
  return (
    <section className="mt-2">
      <dl>
        <UsageField label="Step cost" value={<CostText cost={stats.cost} />} />
        <UsageField
          label="Cache hit rate"
          value={formatCacheHitRate(stats.cache_hit_rate)}
        />
        <UsageField
          label="Elapsed time"
          value={formatDurationMs(stats.elapsed_ms)}
        />
        <UsageField
          label="Active time"
          value={formatDurationMs(stats.active_ms)}
        />
        <UsageField
          label="Waiting time"
          value={formatDurationMs(waitingMs(stats.waiting))}
        />
      </dl>
      <dl className="mt-1 pl-4">
        {WAITING_CAUSES.filter(([cause]) => stats.waiting[cause] > 0).map(
          ([cause, label]) => (
            <UsageField
              key={cause}
              label={label}
              value={formatDurationMs(stats.waiting[cause])}
            />
          ),
        )}
      </dl>
      <dl className="mt-1">
        <UsageField
          label="Rework cost"
          value={
            stats.rework_cost === null ? (
              NOT_RECORDED
            ) : (
              <CostText cost={stats.rework_cost} />
            )
          }
        />
        <UsageField label="Failures" value={String(stats.failures)} />
        <UsageField label="Retries" value={String(stats.retries)} />
        <UsageField label="Takeovers" value={String(stats.takeovers)} />
        <UsageField
          label="Gate refusals"
          value={
            stats.gate_refusals === null
              ? NOT_RECORDED
              : String(stats.gate_refusals)
          }
        />
        <UsageField
          label="Conflict resolutions"
          value={String(stats.conflict_resolutions)}
        />
      </dl>

      {stats.by_model.length > 0 && (
        <>
          <h3 className="mt-4 font-medium">By model</h3>
          <table className="mt-1 w-full text-left">
            <thead className="text-muted">
              <tr>
                <th className="pr-2 font-normal">Model</th>
                <th className="pr-2 font-normal">Provider</th>
                <th className="pr-2 font-normal">Calls</th>
                <th className="pr-2 font-normal">Tokens</th>
                <th className="font-normal">Cost</th>
              </tr>
            </thead>
            <tbody>
              {stats.by_model.map((model) => (
                <tr key={`${model.provider ?? ""}/${model.model ?? ""}`}>
                  <td className="break-all pr-2">{model.model ?? "?"}</td>
                  <td className="pr-2">{model.provider ?? "—"}</td>
                  <td className="pr-2">{model.llm_calls}</td>
                  <td className="pr-2">
                    {formatTokens(
                      model.usage.input +
                        model.usage.output +
                        model.usage.cache_read +
                        model.usage.cache_write,
                    )}
                  </td>
                  <td>
                    <CostText cost={model.cost} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}

      <h3 className="mt-4 font-medium">By token kind</h3>
      <dl className="mt-1">
        {KINDS.filter(
          ([kind]) => kind !== "unsplit" || stats.cost_by_kind.unsplit > 0,
        ).map(([kind, label]) => (
          <UsageField
            key={kind}
            label={label}
            value={formatCostPart(stats.cost, stats.cost_by_kind[kind])}
          />
        ))}
      </dl>

      <h3 className="mt-4 font-medium">Cache rewrites</h3>
      {stats.cache_rewrites.count === 0 ? (
        <p className="mt-1 text-muted">{NO_CACHE_REWRITE}</p>
      ) : (
        <>
          <dl className="mt-1">
            <UsageField
              label="Cache rewrites"
              value={formatRewriteCount(stats.cache_rewrites.count)}
            />
            <UsageField
              label="Tokens written again"
              value={formatTokens(stats.cache_rewrites.tokens)}
            />
            <UsageField
              label="Rewrite cost"
              value={<CostText cost={stats.cache_rewrites.cost} />}
            />
          </dl>
          <table className="mt-1 w-full text-left">
            <thead className="text-muted">
              <tr>
                <th className="pr-2 font-normal">Cause</th>
                <th className="pr-2 font-normal">Rewrites</th>
                <th className="pr-2 font-normal">Tokens</th>
                <th className="font-normal">Rewrite cost</th>
              </tr>
            </thead>
            <tbody>
              {causeRows(stats.cache_rewrites).map((row) => (
                <tr key={row.cause} data-cause={row.cause}>
                  <td className="pr-2">{REWRITE_CAUSE_LABELS[row.cause]}</td>
                  <td className="pr-2">{row.count}</td>
                  <td className="pr-2">{formatTokens(row.tokens)}</td>
                  <td>
                    <CostText cost={row.cost} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {stats.cache_rewrites.by_tool.length > 0 && (
            <>
              <h4 className="mt-2 text-muted">Tool rewrites by tool</h4>
              <table className="mt-1 w-full text-left">
                <thead className="text-muted">
                  <tr>
                    <th className="pr-2 font-normal">Tool</th>
                    <th className="pr-2 font-normal">Rewrites</th>
                    <th className="pr-2 font-normal">Tokens</th>
                    <th className="font-normal">Rewrite cost</th>
                  </tr>
                </thead>
                <tbody>
                  {toolRows(stats.cache_rewrites).map((row) => (
                    <tr key={row.tool} data-tool={row.tool}>
                      <td className="break-all pr-2">{row.tool}</td>
                      <td className="pr-2">{row.count}</td>
                      <td className="pr-2">{formatTokens(row.tokens)}</td>
                      <td>
                        <CostText cost={row.cost} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          )}
        </>
      )}

      <h3 className="mt-4 font-medium">By Agent kind</h3>
      <table className="mt-1 w-full text-left">
        <thead className="text-muted">
          <tr>
            <th className="pr-2 font-normal">Agent kind</th>
            <th className="pr-2 font-normal">Model</th>
            <th className="pr-2 font-normal">Agents</th>
            <th className="pr-2 font-normal">LLM calls</th>
            <th className="pr-2 font-normal">Avg context</th>
            <th className="pr-2 font-normal">Cost</th>
            <th className="pr-2 font-normal">Share</th>
            <th className="font-normal">Cache rewrites</th>
          </tr>
        </thead>
        <tbody>
          {stats.by_agent_kind.map((row) => (
            <tr
              key={`${row.kind}/${row.model ?? ""}`}
              data-agent-kind={row.kind}
            >
              <td className="break-all pr-2">{row.kind}</td>
              <td className="break-all pr-2">{formatKindModel(row.model)}</td>
              <td className="pr-2">{row.agents}</td>
              <td className="pr-2">{row.llm_calls}</td>
              <td className="pr-2">{formatAvgContext(row.avg_context)}</td>
              <td className="pr-2">
                <CostText cost={row.cost} />
              </td>
              <td className="pr-2">{formatShare(row.share)}</td>
              <td>{row.cache_rewrites}</td>
            </tr>
          ))}
        </tbody>
      </table>

      {started.length > 0 && (
        <>
          <h3 className="mt-4 font-medium">Per item</h3>
          <table className="mt-1 w-full text-left">
            <thead className="text-muted">
              <tr>
                <th className="pr-2 font-normal">Item</th>
                <th className="pr-2 font-normal">Status</th>
                <th className="pr-2 font-normal">Cost</th>
                <th className="font-normal">Cache hit rate</th>
              </tr>
            </thead>
            <tbody>
              {started.map(({ id, status, stats: own }) => (
                <tr key={id} data-item={id}>
                  <td className="break-all pr-2">{id}</td>
                  <td className="pr-2">{status}</td>
                  <td className="pr-2">
                    <CostText cost={own?.cost} />
                  </td>
                  <td>{formatCacheHitRate(own?.cache_hit_rate ?? null)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </section>
  );
}
