// The deliverable preview of a step's session: what "Step done" would hand
// on, as the server computes it (`SessionDetail.deliverable`, the engine's
// own rule, ADR 0012). The front holds no rule of its own. It reads the
// session detail query, which `live.ts` refreshes on every `session-change`
// while the session is on screen.

import { useSessionDetail } from './useSessionDetail'

/** `loading` until the session detail is known; `ready` with a `null`
 * deliverable when the session has none, is not in the Archive yet, or has
 * not been named by its Source yet. */
export interface DeliverablePreview {
  status: 'loading' | 'error' | 'ready'
  deliverable: string | null
}

/** `sessionId` is `null` while the Source has not named the session yet, or
 * when the caller does not want the preview loaded. */
export function useDeliverablePreview(
  source: string,
  sessionId: string | null,
): DeliverablePreview {
  const detail = useSessionDetail(source, sessionId ?? undefined)
  if (sessionId === null) return { status: 'ready', deliverable: null }
  if (detail.isError) return { status: 'error', deliverable: null }
  if (detail.isPending) return { status: 'loading', deliverable: null }
  return {
    status: 'ready',
    deliverable: detail.data.found ? detail.data.detail.deliverable : null,
  }
}
