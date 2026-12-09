// The project page's "Repository" section (milestone 6f, spec #191): one
// block per directory (the root, then its worktrees) with its Repository
// status: name and path, HEAD (branch, "detached at <sha>" or branch with
// "no commit yet"), a badge for the git operation underway, the summary of
// the Uncommitted files ("clean" or the counts per kind), the upstream line
// ("vs origin/feat: +2 −1", "no upstream", "upstream origin/feat is gone"),
// the Default branch line, the last commit and the files, collapsed and
// grouped by kind. An unavailable directory shows its reason, nothing else.
// The read and Refresh belong to the page around it (`ProjectPage`); `null`
// is a first read not answered yet. Each worktree's block, never the root's,
// has a "Remove worktree" button (milestone 6n, ADR 0041) that opens its
// confirmation, kept here so it outlives the block it was opened from. Right
// after the path, every block (even an unavailable one) has the "Copy cd
// command" button and the "Open in VS Code" link (spec #491, issue #493).
// The worktrees' blocks are hidden until the "Show worktrees (n)" button is
// pressed (spec #566); the choice is kept in this component, not stored.

import { useId, useState } from 'react'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import type { UncommittedKind } from '../bindings/UncommittedKind'
import { cdCommand } from '../lib/cdCommand'
import { CopyCommand } from './CopyCommand'
import { OpenInVsCode } from './OpenInVsCode'
import { RemoveWorktreeDialog } from './RemoveWorktreeDialog'

export interface ProjectRepositoryState {
  /** One status per directory, root first; `null` until the first read. */
  statuses: RepositoryStatus[] | null
  /** Why the route could not be read, if it could not. */
  error: string | null
  /** A read is in flight: Refresh is disabled. */
  refreshing: boolean
  onRefresh: () => void
}

export interface ProjectRepositoryProps extends ProjectRepositoryState {
  /** The numeric id of the project, for the worktrees' removal. */
  projectId: number
}

const KINDS: UncommittedKind[] = ['staged', 'modified', 'untracked', 'conflicted']

export function ProjectRepository({
  projectId,
  statuses,
  error,
  refreshing,
  onRefresh,
}: ProjectRepositoryProps) {
  const [removing, setRemoving] = useState<{ name: string; path: string } | null>(null)
  const [showWorktrees, setShowWorktrees] = useState(false)
  const worktreesId = useId()
  const [root, ...worktrees] = statuses ?? []
  return (
    <section className="mt-6">
      <div className="flex items-center justify-between gap-4">
        <h2 className="font-display text-lg font-semibold">Repository</h2>
        <button
          type="button"
          disabled={refreshing}
          onClick={onRefresh}
          className="btn-secondary px-3 py-1 text-sm disabled:opacity-50"
        >
          Refresh
        </button>
      </div>
      {error !== null && <p className="mt-2 text-sm text-error">{error}</p>}
      {statuses === null && error === null && (
        <p className="mt-2 text-sm text-muted">Reading repository…</p>
      )}
      {root !== undefined && <DirectoryBlock status={root} onRemove={null} />}
      {worktrees.length > 0 && (
        <>
          <button
            type="button"
            aria-expanded={showWorktrees}
            aria-controls={worktreesId}
            onClick={() => setShowWorktrees((shown) => !shown)}
            className="btn-secondary mt-3 px-3 py-1 text-sm"
          >
            {showWorktrees ? 'Hide' : 'Show'} worktrees ({worktrees.length})
          </button>
          <div id={worktreesId}>
            {showWorktrees &&
              worktrees.map((status) => (
                <DirectoryBlock
                  key={status.path}
                  status={status}
                  onRemove={() => setRemoving({ name: status.name, path: status.path })}
                />
              ))}
          </div>
        </>
      )}
      {removing !== null && (
        <RemoveWorktreeDialog
          projectId={projectId}
          worktree={removing}
          onClose={() => setRemoving(null)}
        />
      )}
    </section>
  )
}

/** `onRemove` is `null` for the root, which is never removed. */
function DirectoryBlock({
  status,
  onRemove,
}: {
  status: RepositoryStatus
  onRemove: (() => void) | null
}) {
  return (
    <div className="mt-3 rounded border border-border bg-surface p-3 text-sm">
      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-wrap items-center gap-x-2">
          <p>
            <span className="font-medium">{status.name}</span>{' '}
            <span className="font-mono text-xs text-muted">{status.path}</span>
          </p>
          <span className="inline-flex shrink-0 items-center gap-1">
            <CopyCommand command={cdCommand(status.path)} label="Copy cd command" />
            <OpenInVsCode path={status.path} />
          </span>
        </div>
        {onRemove !== null && (
          <button
            type="button"
            aria-label={`Remove worktree ${status.name}`}
            onClick={onRemove}
            className="shrink-0 btn-secondary px-2 py-0.5 text-xs"
          >
            Remove worktree
          </button>
        )}
      </div>
      {status.state === 'unavailable' ? (
        <p className="mt-1 text-muted">
          unavailable{status.reason !== null && <>: {status.reason}</>}
        </p>
      ) : (
        <AvailableBlock status={status} />
      )}
    </div>
  )
}

function AvailableBlock({ status }: { status: RepositoryStatus }) {
  const summary = summarize(status)
  return (
    <>
      <p className="mt-1">
        <Head head={status.head} />
        <span className="ml-3 text-muted">{summary}</span>
        {status.operation !== null && (
          <span className="ml-3 rounded bg-warning/15 px-2 py-0.5 text-xs text-warning">
            {status.operation}
          </span>
        )}
      </p>
      <Upstream status={status} />
      <DefaultBranchLine status={status} />
      {status.last_commit !== null && (
        <p className="mt-1 text-muted">
          <span className="text-muted">Last commit</span>{' '}
          <code className="font-mono">{status.last_commit.sha.slice(0, 7)}</code>{' '}
          {status.last_commit.subject}
        </p>
      )}
      {status.files.length > 0 && (
        <details className="mt-1">
          <summary className="cursor-pointer text-muted">Files</summary>
          {KINDS.map((kind) => {
            const files = status.files.filter((file) => file.kind === kind)
            if (files.length === 0) return null
            return (
              <div key={kind} className="mt-1">
                <p className="text-xs font-medium text-muted">{kind}</p>
                <ul className="font-mono text-xs">
                  {files.map((file) => (
                    <li key={file.path}>{file.path}</li>
                  ))}
                </ul>
              </div>
            )
          })}
        </details>
      )}
    </>
  )
}

/** The upstream line: the counts are as of the last fetch (encordia never
 * fetches), so the compared ref is always named. A detached HEAD tracks
 * nothing and shows no line. */
function Upstream({ status }: { status: RepositoryStatus }) {
  if (status.head === null || status.head.branch === null) return null
  const { upstream } = status
  if (upstream === null) return <p className="mt-1 text-muted">no upstream</p>
  const name = <code className="font-mono">{upstream.ref}</code>
  if (upstream.gone) {
    return (
      <p className="mt-1 text-muted">
        upstream {name} is gone
      </p>
    )
  }
  if (upstream.ahead === null || upstream.behind === null) {
    return <p className="mt-1 text-muted">tracks {name}</p>
  }
  return (
    <p className="mt-1 text-muted">
      vs {name}: {`+${upstream.ahead} −${upstream.behind}`}
    </p>
  )
}

/** The Default branch line, as of the last fetch like the upstream's. Left
 * out for an unborn HEAD (nothing to compare) and when the upstream is the
 * Default branch: its line already says it. */
function DefaultBranchLine({ status }: { status: RepositoryStatus }) {
  const { head, default_branch: defaultBranch, upstream } = status
  if (head === null || head.sha === null) return null
  if (defaultBranch === null) {
    return <p className="mt-1 text-muted">no default branch known</p>
  }
  if (upstream !== null && upstream.ref === defaultBranch.ref) return null
  return (
    <p className="mt-1 text-muted">
      vs <code className="font-mono">{defaultBranch.ref}</code>:{' '}
      {`+${defaultBranch.ahead} −${defaultBranch.behind}`}
    </p>
  )
}

function Head({ head }: { head: RepositoryStatus['head'] }) {
  if (head === null) return null
  if (head.branch === null) {
    return (
      <span>
        detached at <code className="font-mono">{head.sha?.slice(0, 7)}</code>
      </span>
    )
  }
  return (
    <span>
      <code className="font-mono">{head.branch}</code>
      {head.sha === null && <span className="ml-2 text-muted">no commit yet</span>}
    </span>
  )
}

/** "clean", or the counts per kind in the order staged, modified,
 * untracked, conflicted, the kinds with none left out. */
function summarize(status: RepositoryStatus): string {
  const counts = KINDS.map((kind) => ({
    kind,
    count: status.files.filter((file) => file.kind === kind).length,
  })).filter(({ count }) => count > 0)
  if (counts.length === 0) return 'clean'
  return counts.map(({ kind, count }) => `${count} ${kind}`).join(' · ')
}
