// What the Subscriptions dialog and the Home's block write for a Source's
// Subscription (milestone 4c, spec #353, ADRs 0036 to 0038). The server sends
// instants and figures, never text: it does not know the browser's time zone
// (ADR 0034), so every time and every "unknown: <reason>" is written here,
// in the browser's time zone.

import type { SubscriptionAccount } from "../bindings/SubscriptionAccount";
import type { SubscriptionLimit } from "../bindings/SubscriptionLimit";
import type { SubscriptionRow } from "../bindings/SubscriptionRow";
import type { SubscriptionUnavailable } from "../bindings/SubscriptionUnavailable";
import { type ContextLevel, contextGauge } from "./contextGauge";

/** What the confirmation before tracking OpenCode says encordia will do
 * (User Story 27): the one place a secret is read and sent. */
export const OPENCODE_TRACKING_CONSENT =
  "reads OpenCode's Claude OAuth access token from `opencode.db` on each check and sends it to `api.anthropic.com/api/oauth/usage` and `/api/oauth/profile`; never stores, refreshes or writes it";

function two(value: number): string {
  return String(value).padStart(2, "0");
}

function clock(date: Date): string {
  return `${two(date.getHours())}:${two(date.getMinutes())}`;
}

function day(date: Date): string {
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
}

/** `HH:MM` in the browser's time zone. */
export function formatClock(instant: string): string {
  return clock(new Date(instant));
}

/** `HH:MM` when the instant is on `now`'s day, else `YYYY-MM-DD HH:MM`, in
 * the browser's time zone. */
export function formatInstant(instant: string, now: Date): string {
  const date = new Date(instant);
  return day(date) === day(now) ? clock(date) : `${day(date)} ${clock(date)}`;
}

/** `YYYY-MM-DD HH:MM` in the browser's time zone. */
function formatDateTime(instant: string): string {
  const date = new Date(instant);
  return `${day(date)} ${clock(date)}`;
}

/** Why a tracked Source has no measurement to show, as `unknown: <reason>`. */
export function unavailableText(unavailable: SubscriptionUnavailable): string {
  switch (unavailable.kind) {
    case "stale":
      return `unknown: no recent measurement: Claude Code has not refreshed it since ${formatDateTime(unavailable.fetched_at)}`;
    case "token_expired":
      return `unknown: OpenCode's token expired at ${formatClock(unavailable.expired_at)}, run OpenCode to renew it`;
    case "refused":
      return `unknown: refused by Anthropic (${unavailable.status})`;
    case "rate_limited":
      return `unknown: rate limited by Anthropic, no check before ${formatClock(unavailable.retry_at)}`;
    case "no_cache":
      return "unknown: Claude Code has not cached a measurement yet";
    case "no_credential":
      return "unknown: OpenCode has no Claude OAuth credential";
    case "unreadable":
      return `unknown: ${unavailable.detail}`;
  }
}

/** What a row shows under its header. */
export type RowContent =
  | { kind: "untracked" }
  | { kind: "text"; text: string }
  | { kind: "limits"; limits: SubscriptionLimit[] };

export function rowContent(row: SubscriptionRow): RowContent {
  if (!row.tracked) return { kind: "untracked" };
  if (row.unavailable !== null)
    return { kind: "text", text: unavailableText(row.unavailable) };
  if (row.measured_at === null) return { kind: "text", text: "measuring…" };
  if (row.limits.length === 0) {
    return { kind: "text", text: "no limit reported for this account" };
  }
  return { kind: "limits", limits: row.limits };
}

/** The account the Source is logged into: email, organization and account
 * type, whichever it gives; `null` when it gives none. */
export function accountText(
  account: SubscriptionAccount | null,
): string | null {
  if (account === null) return null;
  const parts = [
    account.email,
    account.organization_name,
    account.organization_type,
  ].filter((part): part is string => part !== null);
  return parts.length === 0 ? null : parts.join(" · ");
}

/** What one gauge shows. */
export interface LimitGauge {
  label: string;
  /** `25%` for a window, `$352.63 / $400.00` for a spend; `null` for a limit
   * reset since the measurement, whose figure is stale. */
  figure: string | null;
  /** The bar's filled width, 0 to 100. */
  fill: number;
  /** The third of the fraction used, as the Context window gauge's; `null`
   * when there is no figure to colour. */
  level: ContextLevel | null;
  /** The reset time, or why the figure is gone; `null` when the data gives no
   * reset time. */
  note: string | null;
  /** Greyed out: a limit reset since the measurement. */
  faded: boolean;
}

/** A currency written with a `$` sign: USD, or none given. */
function isDollar(currency: string | null): boolean {
  return currency === null || currency === "USD";
}

function amount(value: number, currency: string | null): string {
  return isDollar(currency) ? `$${value.toFixed(2)}` : value.toFixed(2);
}

function spendFigure(limit: SubscriptionLimit): string {
  const used = amount(limit.used_amount ?? 0, limit.currency);
  const allowed = amount(limit.limit_amount ?? 0, limit.currency);
  const suffix = isDollar(limit.currency) ? "" : ` ${limit.currency}`;
  return `${used} / ${allowed}${suffix}`;
}

export function limitGauge(limit: SubscriptionLimit, now: Date): LimitGauge {
  if (limit.state === "reset_since") {
    const since =
      limit.resets_at === null ? "" : ` ${formatInstant(limit.resets_at, now)}`;
    return {
      label: limit.label,
      figure: null,
      fill: 0,
      level: null,
      note: `reset since${since}, no newer measurement`,
      faded: true,
    };
  }
  const note =
    limit.resets_at === null
      ? null
      : `resets ${formatInstant(limit.resets_at, now)}`;
  const current = (
    figure: string,
    used: number,
    allowed: number | undefined,
  ): LimitGauge => {
    const gauge = contextGauge(used, allowed);
    const bar = { fill: gauge?.fill ?? 0, level: gauge?.level ?? null };
    return { label: limit.label, figure, ...bar, note, faded: false };
  };
  if (limit.kind === "spend") {
    return current(
      spendFigure(limit),
      limit.used_amount ?? 0,
      limit.limit_amount ?? undefined,
    );
  }
  if (limit.used_fraction === null) {
    return {
      label: limit.label,
      figure: "?",
      fill: 0,
      level: null,
      note,
      faded: false,
    };
  }
  return current(
    `${Math.round(limit.used_fraction * 100)}%`,
    limit.used_fraction,
    1,
  );
}

/** The limit the navigation's Subscriptions button shows. */
export interface MostLoadedLimit {
  label: string;
  /** The share used as a whole percentage, 0 to 100. */
  percent: number;
  level: ContextLevel;
}

/** The most loaded limit among the Tracked Sources' measured ones (highest
 * percentage; the first wins a tie); `null` when no Source is tracked or no
 * limit has a measured figure. */
export function mostLoadedLimit(
  rows: SubscriptionRow[],
  now: Date = new Date(),
): MostLoadedLimit | null {
  let best: MostLoadedLimit | null = null;
  for (const row of rows) {
    const content = rowContent(row);
    if (content.kind !== "limits") continue;
    for (const limit of content.limits) {
      const gauge = limitGauge(limit, now);
      if (gauge.level === null) continue;
      const percent = Math.round(gauge.fill);
      if (best === null || percent > best.percent) {
        best = { label: gauge.label, percent, level: gauge.level };
      }
    }
  }
  return best;
}
