// The browser tab title of the page that calls it, rewritten whenever its
// parts change (issue #488).

import { useEffect } from 'react'
import { pageTitle } from './pageTitle'

export function useDocumentTitle(parts: Array<string | null | undefined>) {
  const title = pageTitle(parts)
  useEffect(() => {
    document.title = title
  }, [title])
}
