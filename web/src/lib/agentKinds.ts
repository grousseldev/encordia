// What the Usage tab shows of a unit's cost by Agent kind (milestone 7d, spec
// #504): the words of the empty cells. The rows, their order, the average
// Context size and the share of the Step cost come from the API.

import { formatPercent, formatTokens } from "./format";

/** The cell of a figure that cannot be told. */
export const NO_FIGURE = "—";

/** The share of the Step cost as a percentage; a dash when the Step cost or
 * the row's cost is zero or unknown (`null`). */
export function formatShare(share: number | null): string {
  return share === null ? NO_FIGURE : formatPercent(share);
}

/** The average Context size of a row; a dash without a sized call. */
export function formatAvgContext(size: number | null): string {
  return size === null ? NO_FIGURE : formatTokens(size);
}

/** The model of a row; a dash for an agent with no call. */
export function formatKindModel(model: string | null): string {
  return model ?? NO_FIGURE;
}
