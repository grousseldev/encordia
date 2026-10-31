// The Markdown preview of a file of a diff (spec #338, ADR 0033): which
// files have one, and what the modal shows for a blob the server gave or
// could not give. Pure: the click, the request and the rendering are the
// components'.

import type { BlobContent } from '../bindings/BlobContent'
import type { FileDiff } from '../bindings/FileDiff'

/** `.md` or `.markdown`, whatever the case; not `.mdx`. */
export function isMarkdownPath(path: string): boolean {
  return /\.(md|markdown)$/i.test(path)
}

/** A Markdown file that was added, modified or renamed and is not binary;
 * a file other than an added one also needs the new blob its diff names (a
 * pure rename or a change of mode only names none, so it has no preview). */
export function canPreview(file: FileDiff): boolean {
  return (
    isMarkdownPath(file.path) &&
    file.status !== 'deleted' &&
    !file.binary &&
    (file.status === 'added' || file.new_blob !== null)
  )
}

/** The content of an added file, rebuilt from its patch: the `+` lines
 * without the `+` (a `@@` header or a `\ No newline at end of file` marker
 * is never one), ended by a newline unless git said the file has none. */
export function addedFileText(patch: string): string {
  const lines = patch.split('\n')
  const added = lines.filter((line) => line.startsWith('+')).map((line) => line.slice(1))
  if (added.length === 0) return ''
  const noFinalNewline = lines.some((line) => line.startsWith('\\'))
  return added.join('\n') + (noFinalNewline ? '' : '\n')
}

/** What the modal shows: the file's text to render, or the reason it has
 * none. */
export type PreviewContent = { text: string } | { reason: string }

/** The blob read when it could be, else the patch of an added file, else the
 * reason (never an error). `blob` is `null` when no answer came. */
export function previewContent(file: FileDiff, blob: BlobContent | null): PreviewContent {
  if (blob !== null && blob.content !== null) return { text: blob.content }
  if (file.status === 'added') return { text: addedFileText(file.patch) }
  return { reason: blob?.reason ?? 'the content could not be read' }
}
