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

describe("StepCost By Agent kind", () => {
  it("always shows the table, with the Main agent row", () => {
    const html = renderToStaticMarkup(<StepCost stats={unitStats()} />);

    expect(html).toContain("By Agent kind");
    expect(html).toContain('data-agent-kind="Main agent"');
    expect(html).toContain("100.0%");
  });

  it("shows one row per kind and model, in the API order, with its figures", () => {
    const row = (kind: string, model: string | null) => ({
      kind,
      model,
      agents: 2,
      llm_calls: 7,
      avg_context: 42_915,
      cost: known(0.0123, 1),
      share: 0.2,
      cache_rewrites: 3,
    });
    const html = renderToStaticMarkup(
      <StepCost
        stats={unitStats({
          by_agent_kind: [
            row("Main agent", "haiku"),
            row("explore", "haiku"),
            { ...row("untyped", null), avg_context: null, share: null },
          ],
        })}
      />,
    );

    expect(html.indexOf('data-agent-kind="Main agent"')).toBeLessThan(
      html.indexOf('data-agent-kind="explore"'),
    );
    expect(html.indexOf('data-agent-kind="explore"')).toBeLessThan(
      html.indexOf('data-agent-kind="untyped"'),
    );
    expect(html).toContain("42.9k");
    expect(html).toContain("~$0.0123 +?");
    expect(html).toContain("20.0%");
    expect(html).toContain("—");
  });
});
