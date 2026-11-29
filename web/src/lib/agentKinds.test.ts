import { describe, expect, it } from "vitest";
import { formatAvgContext, formatKindModel, formatShare } from "./agentKinds";

describe("formatShare", () => {
  it("shows a percentage with one decimal and a dash without a share", () => {
    expect(formatShare(0.25)).toBe("25.0%");
    expect(formatShare(1)).toBe("100.0%");
    expect(formatShare(null)).toBe("—");
  });
});

describe("formatAvgContext", () => {
  it("shows tokens compactly and a dash without a sized call", () => {
    expect(formatAvgContext(42_915)).toBe("42.9k");
    expect(formatAvgContext(512)).toBe("512");
    expect(formatAvgContext(null)).toBe("—");
  });
});

describe("formatKindModel", () => {
  it("shows the model and a dash for an agent with no call", () => {
    expect(formatKindModel("claude-haiku-5-5")).toBe("claude-haiku-5-5");
    expect(formatKindModel(null)).toBe("—");
  });
});
