import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { CacheRewrites } from "../bindings/CacheRewrites";
import { unitStats } from "../test-data";
import { StepCost } from "./StepCost";

const known = (usd: number, unknown_calls = 0) => ({
  kind: "estimated" as const,
  usd,
  unknown_calls,
});
const nothing = { kind: "unknown" as const, usd: null, unknown_calls: 0 };

function rewrites(): CacheRewrites {
  return {
    count: 3,
    tokens: 120_500,
    cost: known(0.25, 1),
    by_cause: [
      { cause: "user", count: 0, tokens: 0, cost: nothing },
      { cause: "tool", count: 2, tokens: 100_000, cost: known(0.2) },
      { cause: "expired", count: 1, tokens: 20_500, cost: known(0.05, 1) },
      { cause: "unknown", count: 0, tokens: 0, cost: nothing },
    ],
    by_tool: [{ tool: "bash", count: 2, tokens: 100_000, cost: known(0.2) }],
  };
}

describe("StepCost Cache rewrites", () => {
  it("says plainly when the unit had no Cache rewrite", () => {
    const html = renderToStaticMarkup(<StepCost stats={unitStats()} />);

    expect(html).toContain("Cache rewrites");
    expect(html).toContain("No Cache rewrite");
    expect(html).not.toContain("Rewrite cost");
  });

  it("shows the count, the tokens, the Rewrite cost with its +? mark, the causes and the tools", () => {
    const html = renderToStaticMarkup(
      <StepCost stats={unitStats({ cache_rewrites: rewrites() })} />,
    );

    expect(html).toContain("3 Cache rewrites");
    expect(html).toContain("120.5k");
    expect(html).toContain("~$0.2500 +?");
    expect(html).toContain('data-cause="tool"');
    expect(html).toContain('data-cause="expired"');
    expect(html).not.toContain('data-cause="user"');
    expect(html).toContain('data-tool="bash"');
  });
});
