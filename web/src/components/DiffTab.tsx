// The Diff tab of the Workflow page's step panel (spec #177, ADR 0014): the
// Step diff of a step or an item, as the server parsed it. A header says
// whether it is live (the unit still works) or frozen (it stopped), gives
// the file count and totals, warns of other steps that worked in the same
// directory and offers Refresh; below, one collapsible block per file. The
// patch is text a Source or a model wrote: shown line by line as plain
// text (React escapes it), never as HTML, with no syntax highlighting.

import type { DiffOverlap } from '../bindings/DiffOverlap'
import type { FileDiff } from '../bindings/FileDiff'
import type { FileStatus } from '../bindings/FileStatus'
import type { StepDiff } from '../bindings/StepDiff'
import { diffSummary } from '../lib/diffSummary'
import { canPreview } from '../lib/markdownPreview'
import { useMarkdownPreview, type MarkdownPreview } from '../lib/useMarkdownPreview'
import type { LoadedStepDiff } from '../lib/useStepDiff'
import { MarkdownPreviewDialog, type LoadBlob } from './MarkdownPreviewDialog'

/** A file with more changed lines than this (a lockfile, a generated file)
 * starts collapsed. */
export const COLLAPSE_ABOVE_LINES = 400

/** Each status as a colored glyph and its tooltip. */
const GLYPHS: Record<FileStatus, { glyph: string; color: string }> = {
  added: { glyph: '+', color: 'text-success' },
  modified: { glyph: '●', color: 'text-warning' },
  deleted: { glyph: '−', color: 'text-error' },
  renamed: { glyph: '→', color: 'text-info' },
}

/** The glyph of a file status, its tooltip being the status. */
export function StatusGlyph({ status }: { status: FileStatus }) {
  const { glyph, color } = GLYPHS[status]
  return (
    <span className={`font-bold ${color}`} title={status}>
      {glyph}
    </span>
  )
}

export function DiffTab({ diff, loadBlob }: { diff: LoadedStepDiff; loadBlob?: LoadBlob }) {
  const preview = useMarkdownPreview(loadBlob)
  return (
    <>
      <DiffTabBody diff={diff} onPreview={preview.onPreview} />
      <OpenPreview preview={preview} />
    </>
  )
}

/** The modal of the open Markdown preview of a diff tab, if any. */
export function OpenPreview({ preview }: { preview: MarkdownPreview }) {
  if (preview.open === null) return null
  return (
    <MarkdownPreviewDialog
      file={preview.open.file}
      loadBlob={preview.open.loadBlob}
      onClose={preview.close}
    />
  )
}

function DiffTabBody({ diff, onPreview }: { diff: LoadedStepDiff; onPreview?: OnPreview }) {
  switch (diff.status) {
    case 'loading':
      return <p className="mt-4 text-muted">Loading the diff…</p>
    case 'error':
      return <p className="mt-4 text-error">Could not load the diff. Retrying…</p>
    case 'missing':
      return <p className="mt-4 text-muted">This step or item no longer exists.</p>
    case 'ready':
      return (
        <ReadyDiff
          diff={diff.diff}
          refreshing={diff.refreshing}
          onRefresh={diff.refresh}
          onPreview={onPreview}
        />
      )
  }
}

function ReadyDiff({
  diff,
  refreshing,
  onRefresh,
  onPreview,
}: {
  diff: StepDiff
  refreshing: boolean
  onRefresh: () => void
  onPreview?: OnPreview
}) {
  const unavailable = diff.state === 'unavailable'
  return (
    <div className="mt-4">
      <div className="flex items-center gap-2">
        {!unavailable && (
          <span className="rounded bg-surface-2 px-1.5 py-0.5 text-xs font-medium">
            {diff.state === 'live' ? 'Live' : 'Frozen'}
          </span>
        )}
        {!unavailable && <span className="text-muted">{diffSummary(diff)}</span>}
        <RefreshButton refreshing={refreshing} onRefresh={onRefresh} />
      </div>
      {diff.overlaps.length > 0 && <OverlapBanner overlaps={diff.overlaps} />}
      {unavailable ? (
        <p className="mt-2 break-words text-muted">{diff.reason}</p>
      ) : (
        <DiffFiles files={diff.files} onPreview={onPreview} />
      )}
    </div>
  )
}

/** The Refresh button, pushed to the right of its header line. */
export function RefreshButton({
  refreshing,
  onRefresh,
}: {
  refreshing: boolean
  onRefresh: () => void
}) {
  return (
    <button
      type="button"
      disabled={refreshing}
      onClick={onRefresh}
      className="ml-auto rounded border border-border px-2 py-0.5 hover:bg-surface-2 disabled:text-muted"
    >
      Refresh
    </button>
  )
}

/** Opens the Markdown preview of a file (`useMarkdownPreview`). */
export type OnPreview = (file: FileDiff) => void

/** The files of a diff, one collapsible block each; `empty` (default "No
 * changes.") for none; `badge`, when given, is written beside each path;
 * `onPreview`, when given, adds a Preview button to each Markdown file (spec
 * #338). The Step diff and the Directory diff (spec #298) share it. */
export function DiffFiles({
  files,
  empty = 'No changes.',
  badge,
  onPreview,
}: {
  files: FileDiff[]
  empty?: string
  badge?: string
  onPreview?: OnPreview
}) {
  if (files.length === 0) return <p className="mt-2 text-muted">{empty}</p>
  return (
    <div className="mt-2 space-y-2">
      {files.map((file) => (
        <FileBlock
          key={`${file.old_path ?? ''}\n${file.path}`}
          file={file}
          badge={badge}
          onPreview={onPreview}
        />
      ))}
    </div>
  )
}

/** One line per other unit that worked in the same directory meanwhile. */
function OverlapBanner({ overlaps }: { overlaps: DiffOverlap[] }) {
  return (
    <div className="mt-2 rounded border border-warning/40 bg-warning/10 p-2 text-warning">
      {overlaps.map((overlap) => (
        <p key={`${overlap.step_id}\n${overlap.item_id ?? ''}`}>{overlapMessage(overlap)}</p>
      ))}
    </div>
  )
}

function overlapMessage({ step_id, item_id }: DiffOverlap): string {
  const unit = item_id === null ? `Step "${step_id}"` : `Step "${step_id}" (item "${item_id}")`
  return `${unit} also worked in this directory during this step: its changes may appear here.`
}

/** A file's collapsible block: status glyph, path (`old → new` for a
 * rename), the `badge` if any, a Preview button for a Markdown file when an
 * `onPreview` is given, and `+a −d`, then its patch, or "binary". */
function FileBlock({
  file,
  badge,
  onPreview,
}: {
  file: FileDiff
  badge?: string
  onPreview?: OnPreview
}) {
  const path = file.old_path === null ? file.path : `${file.old_path} → ${file.path}`
  return (
    <details
      open={file.additions + file.deletions <= COLLAPSE_ABOVE_LINES}
      className="rounded border border-border"
    >
      <summary className="flex cursor-pointer items-baseline gap-2 px-2 py-1">
        <StatusGlyph status={file.status} />
        <span className="min-w-0 flex-1 break-all font-mono text-xs">{path}</span>
        {badge !== undefined && (
          <span className="shrink-0 rounded bg-surface-2 px-1.5 py-0.5 text-xs font-medium">
            {badge}
          </span>
        )}
        {onPreview !== undefined && canPreview(file) && (
          <button
            type="button"
            onClick={(event) => {
              // A click on the button neither folds nor unfolds the block.
              event.preventDefault()
              onPreview(file)
            }}
            className="shrink-0 rounded border border-border px-1.5 text-xs hover:bg-surface-2"
          >
            Preview
          </button>
        )}
        <span className="shrink-0 font-mono text-xs">{`+${file.additions} −${file.deletions}`}</span>
      </summary>
      {file.binary ? (
        <p className="px-2 py-1 text-xs text-muted">binary</p>
      ) : (
        <Patch patch={file.patch} />
      )}
    </details>
  )
}

/** The hunks, line by line: added green, deleted red, hunk headers muted. */
function Patch({ patch }: { patch: string }) {
  const lines = patch.split('\n')
  // The patch ends with a newline: no last empty line.
  if (lines[lines.length - 1] === '') lines.pop()
  return (
    <div className="overflow-x-auto border-t border-border py-1 font-mono text-xs">
      {lines.map((line, index) => (
        <div key={index} className={`whitespace-pre px-2 ${lineColor(line)}`}>
          {line === '' ? ' ' : line}
        </div>
      ))}
    </div>
  )
}

function lineColor(line: string): string {
  if (line.startsWith('@@') || line.startsWith('\\')) return 'text-muted'
  if (line.startsWith('+')) return 'bg-success/15 text-success'
  if (line.startsWith('-')) return 'bg-error/15 text-error'
  return ''
}
