// The tabs of the Terminal control screen's panel and the `?tab=` value that
// names one: the step of a step's Terminal (its deliverable and "Step done",
// spec #109), the current session's Usage, or the Directory diff of its
// working tree (spec #298).

/** The tabs of the panel. */
export type TerminalPanelTab = 'step' | 'usage' | 'diff'

/** Each tab and its label, in tab bar order: Step only for a Terminal that
 * runs a Workflow step or item. */
export function terminalPanelTabs(hasStep: boolean): [TerminalPanelTab, string][] {
  const tabs: [TerminalPanelTab, string][] = [
    ['usage', 'Usage'],
    ['diff', 'Diff'],
  ]
  return hasStep ? [['step', 'Step'], ...tabs] : tabs
}

/** The tab a `?tab=` value names; any other value (none included) is the
 * default: Step for a step's Terminal, else Usage. */
export function terminalPanelTab(param: string | null, hasStep: boolean): TerminalPanelTab {
  return terminalPanelTabs(hasStep).find(([value]) => value === param)?.[0] ?? (hasStep ? 'step' : 'usage')
}
