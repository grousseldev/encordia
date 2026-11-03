// Which diff the Diff tab of a Step terminal shows (spec #364, ADR 0039): the
// unit's Step diff, or the Directory diff against one base. A choice tied to
// the Terminal: kept across tab changes and a change of current session
// (`/clear`), Step again on another Terminal even when React keeps the
// component mounted from one `/terminals/:id` route to the next. Never in the
// URL nor in the browser's storage.

import { useState } from 'react'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'

export type TerminalDiffChoice = 'step' | DirectoryDiffBase

/** A choice and the Terminal it was made for. */
export interface HeldChoice {
  terminalId: string
  choice: TerminalDiffChoice
}

/** The choice for `terminalId`: the held one when it is that Terminal's,
 * else Step. */
export function heldChoice(held: HeldChoice | null, terminalId: string): TerminalDiffChoice {
  return held?.terminalId === terminalId ? held.choice : 'step'
}

export function useTerminalDiffChoice(
  terminalId: string,
): [TerminalDiffChoice, (choice: TerminalDiffChoice) => void] {
  const [held, setHeld] = useState<HeldChoice | null>(null)
  return [heldChoice(held, terminalId), (choice) => setHeld({ terminalId, choice })]
}
