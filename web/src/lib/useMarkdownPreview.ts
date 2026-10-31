// The open Markdown preview of a diff tab (spec #338, ADR 0033), held at the
// level of the whole tab rather than in a file's block: a refetch that drops
// the file, moves it between the tracked and untracked lists or turns the diff
// into a reason never closes an open modal, and the file and loader are those
// of the click.

import { useState } from 'react'
import type { FileDiff } from '../bindings/FileDiff'
import type { LoadBlob } from '../components/MarkdownPreviewDialog'

export interface MarkdownPreview {
  /** Opens a file's preview; undefined without a `loadBlob`, so the blocks
   * offer no Preview button. */
  onPreview: ((file: FileDiff) => void) | undefined
  /** The file and loader taken at the click, `null` while no modal is open. */
  open: { file: FileDiff; loadBlob: LoadBlob } | null
  close: () => void
}

export function useMarkdownPreview(loadBlob: LoadBlob | undefined): MarkdownPreview {
  const [open, setOpen] = useState<MarkdownPreview['open']>(null)
  return {
    onPreview: loadBlob === undefined ? undefined : (file) => setOpen({ file, loadBlob }),
    open,
    close: () => setOpen(null),
  }
}
