import { describe, expect, it } from "vitest";
import type { CacheRewrites } from "../bindings/CacheRewrites";
import type { Cost } from "../bindings/Cost";
import { causeRows, formatRewriteCount, toolRows } from "./cacheRewrites";

const NONE: Cost = { kind: "unknown", usd: null, unknown_calls: 0 };

function rewrites(overrides: Partial<CacheRewrites> = {}): CacheRewrites {
  return {
    count: 0,
    tokens: 0,
    cost: NONE,
    by_cause: (["user", "tool", "expired", "unknown"] as const).map(
      (cause) => ({
        cause,
        count: 0,
        tokens: 0,
        cost: NONE,
      }),
    ),
    by_tool: [],
    ...overrides,
  };
}

describe("causeRows", () => {
  it("keeps the causes that happened, in the API order", () => {
    const base = rewrites();
    const stats = rewrites({
      by_cause: [
        { ...base.by_cause[0], count: 2, tokens: 10 },
        base.by_cause[1],
        { ...base.by_cause[2], count: 1, tokens: 5 },
        base.by_cause[3],
      ],
    });

    expect(causeRows(stats).map((row) => row.cause)).toEqual([
      "user",
      "expired",
    ]);
  });

  it("has no row when nothing was rewritten", () => {
    expect(causeRows(rewrites())).toEqual([]);
  });
});

describe("toolRows", () => {
  it("puts the tool with the most rewritten tokens first and keeps ties in order", () => {
    const tool = (name: string, tokens: number) => ({
      tool: name,
      count: 1,
      tokens,
      cost: NONE,
    });
    const stats = rewrites({
      by_tool: [tool("read", 5), tool("bash", 90), tool("build", 5)],
    });

    expect(toolRows(stats).map((row) => row.tool)).toEqual([
      "bash",
      "read",
      "build",
    ]);
  });
});

describe("formatRewriteCount", () => {
  it("counts in the right number", () => {
    expect(formatRewriteCount(1)).toBe("1 Cache rewrite");
    expect(formatRewriteCount(4)).toBe("4 Cache rewrites");
  });
});
