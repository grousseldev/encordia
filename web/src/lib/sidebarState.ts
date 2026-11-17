// The pure logic behind the `Layout` sidebar (milestone 11, spec #465): its
// `localStorage` key, reading and writing the user's choice, and the state
// the window width allows. A missing or corrupt stored value, or a
// `localStorage` that throws, is the expanded sidebar: no error, no log.

import { type WidthStorage } from "./panelWidth";

export type SidebarState = "expanded" | "collapsed";

export const SIDEBAR_STORAGE_KEY = "encordia.sidebar";

/** The window widths, in px, where the sidebar shows icons only whatever the
 * stored choice (both bounds included). */
export const ICONS_ONLY_MIN_WIDTH = 800;
export const ICONS_ONLY_MAX_WIDTH = 1024;

export function readSidebarState(storage: WidthStorage | null): SidebarState {
  try {
    return storage?.getItem(SIDEBAR_STORAGE_KEY) === "collapsed"
      ? "collapsed"
      : "expanded";
  } catch {
    return "expanded";
  }
}

export function writeSidebarState(
  storage: WidthStorage | null,
  state: SidebarState,
) {
  try {
    storage?.setItem(SIDEBAR_STORAGE_KEY, state);
  } catch {
    // Storage blocked or full: the choice just is not kept.
  }
}

/** What the sidebar shows in a window `viewport` px wide: icons only from 800
 * to 1024 px, the stored choice elsewhere. The stored choice is never
 * overwritten by this rule. */
export function effectiveSidebarState(
  stored: SidebarState,
  viewport: number,
): SidebarState {
  return viewport >= ICONS_ONLY_MIN_WIDTH && viewport <= ICONS_ONLY_MAX_WIDTH
    ? "collapsed"
    : stored;
}
