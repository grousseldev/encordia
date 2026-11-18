import { describe, expect, it } from "vitest";
import { pageTitle, sessionTitleParts, terminalTitleParts } from "./pageTitle";

describe("pageTitle", () => {
  it("puts the product name after one part", () => {
    expect(pageTitle(["vibetrace"])).toBe("vibetrace · Encordia");
  });

  it("joins several parts with a dot", () => {
    expect(pageTitle(["feature-spec", "vibetrace"])).toBe(
      "feature-spec · vibetrace · Encordia",
    );
  });

  it("ignores empty, null and undefined parts", () => {
    expect(pageTitle(["", null, undefined, "Projects"])).toBe(
      "Projects · Encordia",
    );
  });

  it("is the product name alone with no part", () => {
    expect(pageTitle([])).toBe("Encordia");
    expect(pageTitle([null, undefined])).toBe("Encordia");
  });
});

describe("sessionTitleParts", () => {
  const id = "0123456789abcdef";

  it("uses the Session name first", () => {
    const workflow = {
      id: 1,
      name: "feature-spec",
      step_id: "grill",
      item_id: null,
    };
    expect(sessionTitleParts("my session", workflow, id)).toEqual([
      "my session",
    ]);
  });

  it("falls back to the Workflow and step", () => {
    const workflow = {
      id: 1,
      name: "feature-spec",
      step_id: "grill",
      item_id: null,
    };
    expect(sessionTitleParts(null, workflow, id)).toEqual([
      "feature-spec",
      "grill",
    ]);
  });

  it("falls back to the first 8 characters of the id", () => {
    expect(sessionTitleParts(null, null, id)).toEqual(["Session 01234567"]);
  });
});

describe("terminalTitleParts", () => {
  it("names the Workflow step of a step Terminal", () => {
    const workflow = {
      id: 1,
      name: "feature-spec",
      step_id: "grill",
      item_id: null,
    };
    expect(terminalTitleParts(workflow, "/home/me/vibetrace")).toEqual([
      "feature-spec",
      "grill",
    ]);
  });

  it("names the last segment of the working directory otherwise", () => {
    expect(terminalTitleParts(null, "/home/me/vibetrace")).toEqual([
      "Terminal",
      "vibetrace",
    ]);
  });
});
