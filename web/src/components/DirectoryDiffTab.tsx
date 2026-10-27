// The Diff tab of the session page's side panel (spec #298, ADR 0030): the
// Directory diff of the session's working tree, as the server parsed it. The
// header names the directory and the base and says the diff holds the
// directory's changes now, not only the session's; below, the files drawn as
// the Step diff's (`DiffFiles`). A directory with no diff shows its reason,
// never an error.

import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { DirectoryDiffBaseUsed } from '../bindings/DirectoryDiffBaseUsed'
import { diffSummary } from '../lib/diffSummary'
import type { LoadedDirectoryDiff } from '../lib/useDirectoryDiff'
import { DiffFiles } from './DiffTab'

export function DirectoryDiffTab({ diff }: { diff: LoadedDirectoryDiff }) {
  switch (diff.status) {
    case 'loading':
      return <p className="mt-4 text-neutral-500">Loading the diff…</p>
    case 'error':
      return <p className="mt-4 text-red-600">Could not load the diff. Retrying…</p>
    case 'missing':
      return <p className="mt-4 text-neutral-500">This session no longer exists.</p>
    case 'ready':
      return <ReadyDirectoryDiff diff={diff.diff} />
  }
}

function ReadyDirectoryDiff({ diff }: { diff: DirectoryDiff }) {
  return (
    <div className="mt-4">
      <p className="break-all font-mono text-xs">{diff.directory}</p>
      {diff.base !== null && <p className="mt-1 text-neutral-600">{baseLabel(diff.base)}</p>}
      {diff.base === null ? (
        <p className="mt-2 break-words text-neutral-500">{diff.reason}</p>
      ) : (
        <>
          <p className="mt-1 text-xs text-neutral-500">
            This holds the changes of this directory now, not only this session&apos;s.
          </p>
          <p className="mt-2 text-neutral-600">{diffSummary(diff)}</p>
          <DiffFiles files={diff.files} />
        </>
      )}
    </div>
  )
}

/** "Against HEAD (0123456)", or "(no commit yet)" for an unborn `HEAD`. */
function baseLabel({ ref, commit }: DirectoryDiffBaseUsed): string {
  return `Against ${ref} (${commit === null ? 'no commit yet' : commit.slice(0, 7)})`
}
