// The Diff tab of the session page's side panel (spec #298, ADR 0030): the
// Directory diff of the session's working tree, as the server parsed it. The
// header names the directory and the base, offers the bases (Branch and
// Uncommitted, or Uncommitted alone with the reason Branch is not offered)
// and Refresh, and says the diff holds the directory's changes now, not only
// the session's; below, the tracked files drawn as the Step diff's
// (`DiffFiles`), then the untracked ones in a collapsed section (spec #326).
// A directory with no diff shows its reason, never an error.

import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'
import type { DirectoryDiffBaseUsed } from '../bindings/DirectoryDiffBaseUsed'
import { diffSummary } from '../lib/diffSummary'
import { selectedBase, type LoadedDirectoryDiff } from '../lib/useDirectoryDiff'
import { splitUntracked, type FileGroup } from '../lib/untrackedFiles'
import { DiffFiles, RefreshButton } from './DiffTab'
import type { LoadBlob } from './MarkdownPreviewDialog'

/** Each base's label in the switch. */
const BASE_LABELS: Record<DirectoryDiffBase, string> = {
  branch: 'Branch',
  head: 'Uncommitted',
}

export function DirectoryDiffTab({
  diff,
  missing = 'This session no longer exists.',
  loadBlob,
}: {
  diff: LoadedDirectoryDiff
  /** What stands in when the Archive does not hold the session: on the
   * session page it is gone, beside a Terminal it is not indexed yet. */
  missing?: string
  /** Reads a blob of the session's directory; adds a Preview button to each
   * Markdown file, tracked or untracked (spec #338). */
  loadBlob?: LoadBlob
}) {
  switch (diff.status) {
    case 'loading':
      return <p className="mt-4 text-neutral-500">Loading the diff…</p>
    case 'error':
      return <p className="mt-4 text-red-600">Could not load the diff. Retrying…</p>
    case 'missing':
      return <p className="mt-4 text-neutral-500">{missing}</p>
    case 'ready':
      return <ReadyDirectoryDiff {...diff} loadBlob={loadBlob} />
  }
}

function ReadyDirectoryDiff({
  diff,
  base,
  onSelectBase,
  refreshing,
  refresh,
  loadBlob,
}: {
  diff: DirectoryDiff
  base: DirectoryDiffBase
  onSelectBase: (base: DirectoryDiffBase) => void
  refreshing: boolean
  refresh: () => void
  loadBlob?: LoadBlob
}) {
  return (
    <div className="mt-4">
      <p className="break-all font-mono text-xs">{diff.directory}</p>
      <div className="mt-1 flex items-center gap-2">
        <BaseSwitch diff={diff} asked={base} onSelectBase={onSelectBase} />
        <RefreshButton refreshing={refreshing} onRefresh={refresh} />
      </div>
      {diff.branch_unavailable !== null && (
        <p className="mt-1 break-words text-xs text-neutral-500">
          Branch is not offered: {diff.branch_unavailable}
        </p>
      )}
      {diff.base !== null && (
        <p className="mt-1 text-neutral-600">{`Against ${baseLabel(diff.base)}`}</p>
      )}
      {diff.base === null ? (
        <p className="mt-2 break-words text-neutral-500">{diff.reason}</p>
      ) : (
        <DiffBody diff={diff} against={baseLabel(diff.base)} loadBlob={loadBlob} />
      )}
    </div>
  )
}

/** The tracked files with the header summary, then the Untracked section;
 * `against` names the base in the empty message. */
function DiffBody({
  diff,
  against,
  loadBlob,
}: {
  diff: DirectoryDiff
  against: string
  loadBlob?: LoadBlob
}) {
  const { tracked, untracked } = splitUntracked(diff)
  const empty =
    untracked.files.length === 0
      ? `No changes against ${against}.`
      : `No tracked changes against ${against}.`
  return (
    <>
      <p className="mt-1 text-xs text-neutral-500">
        This holds the changes of this directory now, not only this session&apos;s.
      </p>
      <p className="mt-2 text-neutral-600">{diffSummary(tracked)}</p>
      <DiffFiles files={tracked.files} empty={empty} loadBlob={loadBlob} />
      {untracked.files.length > 0 && <UntrackedSection untracked={untracked} loadBlob={loadBlob} />}
    </>
  )
}

/** The untracked files, collapsed each time the tab opens (the state is not
 * kept): the count and the totals stay visible. */
function UntrackedSection({ untracked, loadBlob }: { untracked: FileGroup; loadBlob?: LoadBlob }) {
  return (
    <details className="mt-4">
      <summary className="flex cursor-pointer items-baseline gap-2">
        <span className="font-medium">{`Untracked (${untracked.files.length})`}</span>
        <span className="font-mono text-xs text-neutral-600">
          {`+${untracked.additions} −${untracked.deletions}`}
        </span>
      </summary>
      <DiffFiles files={untracked.files} badge="untracked" loadBlob={loadBlob} />
    </details>
  )
}

/** The bases the server offers, the selected one pressed. Nothing when none
 * is offered (no diff at all). */
function BaseSwitch({
  diff,
  asked,
  onSelectBase,
}: {
  diff: DirectoryDiff
  asked: DirectoryDiffBase
  onSelectBase: (base: DirectoryDiffBase) => void
}) {
  const selected = selectedBase(asked, diff.available_bases)
  return (
    <div className="flex gap-1">
      {diff.available_bases.map((base) => (
        <button
          key={base}
          type="button"
          aria-pressed={base === selected}
          onClick={() => onSelectBase(base)}
          className={`rounded border px-2 py-0.5 ${
            base === selected
              ? 'border-neutral-900 bg-neutral-900 text-white'
              : 'border-neutral-300 hover:bg-neutral-50'
          }`}
        >
          {BASE_LABELS[base]}
        </button>
      ))}
    </div>
  )
}

/** "HEAD (0123456)", or "HEAD (no commit yet)" for an unborn `HEAD`. */
function baseLabel({ ref, commit }: DirectoryDiffBaseUsed): string {
  return `${ref} (${commit === null ? 'no commit yet' : commit.slice(0, 7)})`
}
