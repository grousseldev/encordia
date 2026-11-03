import { useCallback } from 'react'
import { fetchSessionBlob } from '../lib/api'
import type { LoadedDirectoryDiff } from '../lib/useDirectoryDiff'
import { DirectoryDiffTab } from './DirectoryDiffTab'

/** The Directory diff of a Terminal's current session, its blobs read
 * through the session's route; shared by the Diff tab of a Terminal with no
 * step and the Branch and Uncommitted views of a Step terminal. */
export function TerminalDirectoryDiff({
  source,
  sessionId,
  diff,
  showBases = true,
}: {
  source: string
  sessionId: string
  diff: LoadedDirectoryDiff
  showBases?: boolean
}) {
  const loadBlob = useCallback(
    (sha: string) => fetchSessionBlob(source, sessionId, sha),
    [source, sessionId],
  )
  return (
    <DirectoryDiffTab
      diff={diff}
      missing="The diff shows once the session is indexed."
      loadBlob={loadBlob}
      showBases={showBases}
    />
  )
}
