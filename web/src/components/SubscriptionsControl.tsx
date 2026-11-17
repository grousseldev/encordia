// The sidebar's "Subscriptions" button and the modal it opens (milestone 4c,
// spec #353; milestone 11, spec #465). The caller owns whether it is open, so
// closing the modal leaves the page, and everything it had, as it was. Under
// its label the button shows the gauge of the most loaded limit (`limit`, from
// `mostLoadedLimit`), or none when `limit` is null; collapsed, it keeps its
// icon and a thin gauge bar.

import { GAUGE_BAR_CLASS, GAUGE_TEXT_CLASS } from "../lib/gaugeColors";
import type { MostLoadedLimit } from "../lib/subscriptions";
import { SubscriptionsDialog } from "./SubscriptionsDialog";

export interface SubscriptionsControlProps {
  open: boolean;
  onOpen: () => void;
  onClose: () => void;
  /** The most loaded limit among the Tracked Sources; none draws no gauge. */
  limit?: MostLoadedLimit | null;
  /** The sidebar shows icons only. */
  collapsed?: boolean;
}

export function SubscriptionsControl({
  open,
  onOpen,
  onClose,
  limit = null,
  collapsed = false,
}: SubscriptionsControlProps) {
  return (
    <>
      <button
        type="button"
        aria-haspopup="dialog"
        aria-label={collapsed ? "Subscriptions" : undefined}
        title={
          limit === null
            ? "Subscriptions"
            : `Subscriptions: ${limit.label}, ${limit.percent}%`
        }
        onClick={onOpen}
        className={`flex w-full flex-wrap items-center gap-x-3 gap-y-2 rounded-md border border-transparent py-2 text-left font-medium text-muted hover:bg-surface-2 hover:text-text ${collapsed ? "justify-center px-2" : "px-2.5"}`}
      >
        <svg
          viewBox="0 0 24 24"
          aria-hidden="true"
          className="size-5 flex-none fill-none stroke-current stroke-[1.8]"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M4 18a8 8 0 1 1 16 0" />
          <path d="M12 18l4-6" />
        </svg>
        {!collapsed && <span>Subscriptions</span>}
        {limit !== null && (
          <span className="flex flex-[1_0_100%] items-center gap-2 text-xs">
            <span
              role="presentation"
              className="h-1.5 flex-1 overflow-hidden rounded-full bg-border"
            >
              <span
                className={`block h-full rounded-full ${GAUGE_BAR_CLASS[limit.level]}`}
                style={{ width: `${limit.percent}%` }}
              />
            </span>
            {!collapsed && (
              <span
                className={`font-display font-semibold tabular-nums ${GAUGE_TEXT_CLASS[limit.level]}`}
              >
                {limit.percent}%
              </span>
            )}
          </span>
        )}
      </button>
      {open && <SubscriptionsDialog onClose={onClose} />}
    </>
  );
}
