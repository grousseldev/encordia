import { describe, expect, it } from "vitest";
import {
  effectiveSidebarState,
  readSidebarState,
  SIDEBAR_STORAGE_KEY,
  writeSidebarState,
} from "./sidebarState";

/** A `Storage` stand-in holding strings. */
function memoryStorage(initial: Record<string, string> = {}) {
  const items = new Map(Object.entries(initial));
  return {
    items,
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => void items.set(key, value),
    removeItem: (key: string) => void items.delete(key),
  };
}

const throwingStorage = {
  getItem: () => {
    throw new Error("denied");
  },
  setItem: () => {
    throw new Error("denied");
  },
  removeItem: () => {
    throw new Error("denied");
  },
};

describe("readSidebarState", () => {
  it("is expanded when nothing is stored", () => {
    expect(readSidebarState(memoryStorage())).toBe("expanded");
  });

  it("reads a stored collapsed choice", () => {
    expect(
      readSidebarState(memoryStorage({ [SIDEBAR_STORAGE_KEY]: "collapsed" })),
    ).toBe("collapsed");
  });

  it("is expanded for a corrupt value", () => {
    expect(
      readSidebarState(memoryStorage({ [SIDEBAR_STORAGE_KEY]: "narrow" })),
    ).toBe("expanded");
  });

  it("is expanded without a storage or with one that throws", () => {
    expect(readSidebarState(null)).toBe("expanded");
    expect(readSidebarState(throwingStorage)).toBe("expanded");
  });
});

describe("writeSidebarState", () => {
  it("keeps the choice under the key, so a reload finds it", () => {
    const storage = memoryStorage();
    writeSidebarState(storage, "collapsed");
    expect(storage.items.get("encordia.sidebar")).toBe("collapsed");
    expect(readSidebarState(storage)).toBe("collapsed");
    writeSidebarState(storage, "expanded");
    expect(readSidebarState(storage)).toBe("expanded");
  });

  it("swallows a storage that throws or is missing", () => {
    expect(() => writeSidebarState(throwingStorage, "collapsed")).not.toThrow();
    expect(() => writeSidebarState(null, "collapsed")).not.toThrow();
  });
});

describe("effectiveSidebarState", () => {
  it("follows the stored choice in a wide window", () => {
    expect(effectiveSidebarState("expanded", 1440)).toBe("expanded");
    expect(effectiveSidebarState("collapsed", 1440)).toBe("collapsed");
  });

  it("is icons only from 800 to 1024 px whatever the stored choice", () => {
    expect(effectiveSidebarState("expanded", 800)).toBe("collapsed");
    expect(effectiveSidebarState("expanded", 1000)).toBe("collapsed");
    expect(effectiveSidebarState("expanded", 1024)).toBe("collapsed");
  });

  it("follows the stored choice just outside that range", () => {
    expect(effectiveSidebarState("expanded", 799)).toBe("expanded");
    expect(effectiveSidebarState("expanded", 1025)).toBe("expanded");
  });
});
