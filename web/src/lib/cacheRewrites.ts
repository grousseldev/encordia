// What the Usage tab shows of a unit's Cache rewrites (milestone 7d, spec
// #504, ADR 0053): the text of the block, the causes that happened in the
// order the API gives them, the tools by the tokens they made rewrite.
// Nothing is computed here but the order and the words.

import type { CacheRewrites } from "../bindings/CacheRewrites";
import type { RewriteByCause } from "../bindings/RewriteByCause";
import type { RewriteByTool } from "../bindings/RewriteByTool";
import type { RewriteCause } from "../bindings/RewriteCause";

/** What a unit with no Cache rewrite says. */
export const NO_CACHE_REWRITE = "No Cache rewrite";

/** The Rewrite causes as the Usage tab names them. */
export const REWRITE_CAUSE_LABELS: Record<RewriteCause, string> = {
  user: "User",
  tool: "Tool",
  expired: "Expired",
  unknown: "Unknown",
};

/** The causes that really happened, in the API's order (user, tool, expired,
 * unknown): a cause with no rewrite has no row. */
export function causeRows(rewrites: CacheRewrites): RewriteByCause[] {
  return rewrites.by_cause.filter((cause) => cause.count > 0);
}

/** The tools that made the cache expire, the one that wrote the most tokens
 * again first; a tie keeps the API's order. */
export function toolRows(rewrites: CacheRewrites): RewriteByTool[] {
  return rewrites.by_tool
    .map((tool, position) => ({ tool, position }))
    .sort((a, b) => b.tool.tokens - a.tool.tokens || a.position - b.position)
    .map(({ tool }) => tool);
}

/** The number of Cache rewrites, with its noun in the right number. */
export function formatRewriteCount(count: number): string {
  return count === 1 ? "1 Cache rewrite" : `${count} Cache rewrites`;
}
