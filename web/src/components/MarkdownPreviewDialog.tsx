// The Markdown preview of a file of a diff (spec #338, ADR 0033): a large
// modal titled by the file's path, with the file's full content rendered as
// Markdown. The title and the Close button stay in place, only the rendering
// scrolls. The content is the new blob the diff names, read when the modal
// opens; when it cannot be read, an added file shows its patch's content and
// any other file the reason, never an error.

import { useEffect, useState } from 'react'
import type { BlobContent } from '../bindings/BlobContent'
import type { FileDiff } from '../bindings/FileDiff'
import { previewContent, type PreviewContent } from '../lib/markdownPreview'
import { Dialog, DIALOG_SAFE_ATTRIBUTE } from './Dialog'
import { MarkdownText } from './MarkdownText'

/** Reads the content of a blob by its id (`FileDiff.new_blob`). */
export type LoadBlob = (sha: string) => Promise<BlobContent>

export type PreviewState = { status: 'loading' } | { status: 'ready'; content: PreviewContent }

/** `file` and `loadBlob` are read when the modal opens: `useMarkdownPreview`
 * keeps the ones taken at the click, so a refresh of the diff changes nothing
 * here. */
export function MarkdownPreviewDialog({
  file,
  loadBlob,
  onClose,
}: {
  file: FileDiff
  loadBlob: LoadBlob
  onClose: () => void
}) {
  const [state, setState] = useState<PreviewState>({ status: 'loading' })
  useEffect(() => {
    let current = true
    const blob =
      file.new_blob === null ? Promise.resolve(null) : loadBlob(file.new_blob).catch(() => null)
    void blob.then((read) => {
      if (current) setState({ status: 'ready', content: previewContent(file, read) })
    })
    return () => {
      current = false
    }
  }, [file, loadBlob])
  return <MarkdownPreviewView path={file.path} state={state} onClose={onClose} />
}

export function MarkdownPreviewView({
  path,
  state,
  onClose,
}: {
  path: string
  state: PreviewState
  onClose: () => void
}) {
  const safe = { [DIALOG_SAFE_ATTRIBUTE]: '' }
  return (
    <Dialog title={path} onClose={onClose} widthClass="max-w-4xl">
      <div className="max-h-[70vh] overflow-y-auto px-4 py-3 text-sm">
        {state.status === 'loading' ? (
          <p className="text-neutral-500">Loading the file…</p>
        ) : 'text' in state.content ? (
          <MarkdownText text={state.content.text} />
        ) : (
          <p className="break-words text-neutral-500">{state.content.reason}</p>
        )}
      </div>
      <div className="flex justify-end border-t border-neutral-200 px-4 py-2 text-sm">
        <button
          type="button"
          {...safe}
          onClick={onClose}
          className="rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50"
        >
          Close
        </button>
      </div>
    </Dialog>
  )
}
