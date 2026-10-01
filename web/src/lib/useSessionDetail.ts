// The session detail query, shared by the session page and the Terminal
// control screen's side panel: one key (`sessionKeys.detail`), so both read and
// live-refresh the same cache entry.

import { useQuery } from '@tanstack/react-query'
import { fetchSessionDetail, sessionKeys } from './api'

export function useSessionDetail(source: string | undefined, sessionId: string | undefined) {
  return useQuery({
    queryKey: sessionKeys.detail(source ?? '', sessionId ?? ''),
    queryFn: () => fetchSessionDetail(source ?? '', sessionId ?? ''),
    enabled: source !== undefined && sessionId !== undefined,
  })
}
