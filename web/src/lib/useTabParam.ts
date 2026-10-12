// The open tab of a page, kept in its URL's `?tab=` so it outlives a reload
// and a click elsewhere on the page: the default tab is left out of the URL,
// and a change replaces the history entry rather than adding one.

import { useCallback } from 'react'
import { useSearchParams } from 'react-router'

/** The tab `?tab=` names, read by `parse`, and the function that opens
 * another; `defaultTab` is the one an absent `?tab=` means. */
export function useTabParam<T extends string>(
  parse: (param: string | null) => T,
  defaultTab: T,
): [T, (tab: T) => void] {
  const [searchParams, setSearchParams] = useSearchParams()
  const selectTab = useCallback(
    (tab: T) => {
      setSearchParams(
        (current) => {
          const next = new URLSearchParams(current)
          if (tab === defaultTab) next.delete('tab')
          else next.set('tab', tab)
          return next
        },
        { replace: true },
      )
    },
    [setSearchParams, defaultTab],
  )
  return [parse(searchParams.get('tab')), selectTab]
}
