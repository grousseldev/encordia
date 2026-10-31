// The Diff tab of the Workflow page's step panel (spec #177, ADR 0014): the
// Step diff of a step or an item, as the server parsed it. A header says
// whether it is live (the unit still works) or frozen (it stopped), gives
// the file count and totals, warns of other steps that worked in the same
// directory and offers Refresh; below, one collapsible block per file. The
// patch is text a Source or a model wrote: shown line by line as plain
// text (React escapes it), never as HTML, with no syntax highlighting.

import { useState } from 'react'
import type { DiffOverlap } from '../bindings/DiffOverlap'
import type { FileDiff } from '../bindings/FileDiff'
import type { FileStatus } from '../bindings/FileStatus'
import type { StepDiff } from '../bindings/StepDiff'
import { diffSummary } from '../lib/diffSummary'
import { canPreview } from '../lib/markdownPreview'
import type { LoadedStepDiff } from '../lib/useStepDiff'
import { MarkdownPreviewDialog, type LoadBlob } from './MarkdownPreviewDialog'

/** A file with more changed lines than this (a lockfile, a generated file)
 * starts collapsed. */
export const COLLAPSE_ABOVE_LINES = 400

/** Each status as a colored glyph and its tooltip. */
const GLYPHS: Record<FileStatus, { glyph: string; color: string }> = {
  added: { glyph: '+', color: 'text-green-700' },
  modified: { glyph: '●', color: 'text-yellow-600' },
  deleted: { glyph: '−', color: 'text-red-700' },
  renamed: { glyph: '→', color: 'text-blue-700' },
}

export function DiffTab({ diff, loadBlob }: { diff: LoadedStepDiff; loadBlob?: LoadBlob }) {
  switch (diff.status) {
    case 'loading':
      return <p className="mt-4 text-neutral-500">Loading the diff…</p>
    case 'error':
      return <p className="mt-4 text-red-600">Could not load the diff. Retrying…</p>
    case 'missing':
      return <p className="mt-4 text-neutral-500">This step or item no longer exists.</p>
    case 'ready':
      return (
        <ReadyDiff
          diff={diff.diff}
          refreshing={diff.refreshing}
          onRefresh={diff.refresh}
          loadBlob={loadBlob}
        />
      )
  }
}

function ReadyDiff({
  diff,
  refreshing,
  onRefresh,
  loadBlob,
}: {
  diff: StepDiff
  refreshing: boolean
  onRefresh: () => void
  loadBlob?: LoadBlob
}) {
  const unavailable = diff.state === 'unavailable'
  return (
    <div className="mt-4">
      <div className="flex items-center gap-2">
        {!unavailable && (
          <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-[11px] font-medium">
            {diff.state === 'live' ? 'Live' : 'Frozen'}
          </span>
        )}
        {!unavailable && <span className="text-neutral-600">{diffSummary(diff)}</span>}
        <RefreshButton refreshing={refreshing} onRefresh={onRefresh} />
      </div>
      {diff.overlaps.length > 0 && <OverlapBanner overlaps={diff.overlaps} />}
      {unavailable ? (
        <p className="mt-2 break-words text-neutral-500">{diff.reason}</p>
      ) : (
        <DiffFiles files={diff.files} loadBlob={loadBlob} />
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
      className="ml-auto rounded border border-neutral-300 px-2 py-0.5 hover:bg-neutral-50 disabled:text-neutral-400"
    >
      Refresh
    </button>
  )
}

/** The files of a diff, one collapsible block each; `empty` (default "No
 * changes.") for none; `badge`, when given, is written beside each path;
 * `loadBlob`, when given, adds a Preview button to each Markdown file (spec
 * #338). The Step diff and the Directory diff (spec #298) share it. */
export function DiffFiles({
  files,
  empty = 'No changes.',
  badge,
  loadBlob,
}: {
  files: FileDiff[]
  empty?: string
  badge?: string
  loadBlob?: LoadBlob
}) {
  if (files.length === 0) return <p className="mt-2 text-neutral-500">{empty}</p>
  return (
    <div className="mt-2 space-y-2">
      {files.map((file) => (
        <FileBlock
          key={`${file.old_path ?? ''}\n${file.path}`}
          file={file}
          badge={badge}
          loadBlob={loadBlob}
        />
      ))}
    </div>
  )
}

/** One line per other unit that worked in the same directory meanwhile. */
function OverlapBanner({ overlaps }: { overlaps: DiffOverlap[] }) {
  return (
    <div className="mt-2 rounded border border-amber-300 bg-amber-50 p-2 text-amber-900">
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
 * rename), the `badge` if any, a Preview button for a Markdown file when a
 * `loadBlob` is given, and `+a −d`, then its patch, or "binary". */
function FileBlock({
  file,
  badge,
  loadBlob,
}: {
  file: FileDiff
  badge?: string
  loadBlob?: LoadBlob
}) {
  const { glyph, color } = GLYPHS[file.status]
  const path = file.old_path === null ? file.path : `${file.old_path} → ${file.path}`
  // The file and loader taken at the click: a refresh of the diff gives this
  // block a new `file`, never an open modal another content.
  const [preview, setPreview] = useState<{ file: FileDiff; loadBlob: LoadBlob } | null>(null)
  return (
    <div>
      <details
        open={file.additions + file.deletions <= COLLAPSE_ABOVE_LINES}
        className="rounded border border-neutral-200"
      >
        <summary className="flex cursor-pointer items-baseline gap-2 px-2 py-1">
          <span className={`font-bold ${color}`} title={file.status}>
            {glyph}
          </span>
          <span className="min-w-0 flex-1 break-all font-mono text-xs">{path}</span>
          {badge !== undefined && (
            <span className="shrink-0 rounded bg-neutral-100 px-1.5 py-0.5 text-[11px] font-medium">
              {badge}
            </span>
          )}
          {loadBlob !== undefined && canPreview(file) && (
            <button
              type="button"
              onClick={(event) => {
                // A click on the button neither folds nor unfolds the block.
                event.preventDefault()
                setPreview({ file, loadBlob })
              }}
              className="shrink-0 rounded border border-neutral-300 px-1.5 text-[11px] hover:bg-neutral-50"
            >
              Preview
            </button>
          )}
          <span className="shrink-0 font-mono text-xs">{`+${file.additions} −${file.deletions}`}</span>
        </summary>
        {file.binary ? (
          <p className="px-2 py-1 text-xs text-neutral-500">binary</p>
        ) : (
          <Patch patch={file.patch} />
        )}
      </details>
      {preview !== null && (
        <MarkdownPreviewDialog
          file={preview.file}
          loadBlob={preview.loadBlob}
          onClose={() => setPreview(null)}
        />
      )}
    </div>
  )
}

/** The hunks, line by line: added green, deleted red, hunk headers muted. */
function Patch({ patch }: { patch: string }) {
  const lines = patch.split('\n')
  // The patch ends with a newline: no last empty line.
  if (lines[lines.length - 1] === '') lines.pop()
  return (
    <div className="overflow-x-auto border-t border-neutral-200 py-1 font-mono text-xs">
      {lines.map((line, index) => (
        <div key={index} className={`whitespace-pre px-2 ${lineColor(line)}`}>
          {line === '' ? ' ' : line}
        </div>
      ))}
    </div>
  )
}

function lineColor(line: string): string {
  if (line.startsWith('@@') || line.startsWith('\\')) return 'text-neutral-500'
  if (line.startsWith('+')) return 'bg-green-50 text-green-800'
  if (line.startsWith('-')) return 'bg-red-50 text-red-800'
  return ''
}
