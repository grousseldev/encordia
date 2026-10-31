import { describe, expect, it } from 'vitest'
import { fileDiff } from '../test-data'
import { addedFileText, canPreview, isMarkdownPath, previewContent } from './markdownPreview'

describe('isMarkdownPath', () => {
  it('accepts .md and .markdown whatever the case, at any depth', () => {
    for (const path of ['README.md', 'docs/adr/0033-x.md', 'NOTES.MD', 'a.Markdown', 'dir.d/b.markdown']) {
      expect(isMarkdownPath(path), path).toBe(true)
    }
  })

  it('refuses .mdx, other extensions and a bare name', () => {
    for (const path of ['page.mdx', 'notes.txt', 'md', 'a.md.bak', 'a.mdown', 'dir.md/file', 'markdown']) {
      expect(isMarkdownPath(path), path).toBe(false)
    }
  })
})

describe('addedFileText', () => {
  it('is the + lines of the patch without their +, with no @@ header', () => {
    const patch = '@@ -0,0 +1,3 @@\n+# Title\n+\n+Some text\n'

    expect(addedFileText(patch)).toBe('# Title\n\nSome text\n')
  })

  it('drops the "\\ No newline at end of file" marker, and so the final newline', () => {
    const patch = '@@ -0,0 +1,2 @@\n+# Title\n+last line\n\\ No newline at end of file\n'

    expect(addedFileText(patch)).toBe('# Title\nlast line')
  })

  it('keeps a line that itself starts with ++ or @@ once its + is removed', () => {
    const patch = '@@ -0,0 +1,2 @@\n+++ not a header\n+@@ not a hunk\n'

    expect(addedFileText(patch)).toBe('++ not a header\n@@ not a hunk\n')
  })

  it('is empty for an empty patch', () => {
    expect(addedFileText('')).toBe('')
  })
})

describe('canPreview', () => {
  it('is true for a Markdown file that was added, modified or renamed', () => {
    for (const status of ['added', 'modified', 'renamed'] as const) {
      expect(canPreview(fileDiff({ path: 'a.md', status })), status).toBe(true)
    }
  })

  it('is false for a deleted or binary Markdown file and for any other extension', () => {
    expect(canPreview(fileDiff({ path: 'a.md', status: 'deleted' }))).toBe(false)
    expect(canPreview(fileDiff({ path: 'a.md', binary: true }))).toBe(false)
    expect(canPreview(fileDiff({ path: 'a.txt' }))).toBe(false)
    expect(canPreview(fileDiff({ path: 'a.mdx' }))).toBe(false)
  })

  it('is false for a modified or renamed file whose diff names no new blob', () => {
    for (const status of ['modified', 'renamed'] as const) {
      expect(canPreview(fileDiff({ path: 'a.md', status, new_blob: null })), status).toBe(false)
    }
    expect(canPreview(fileDiff({ path: 'a.md', status: 'added', new_blob: null }))).toBe(true)
  })
})

describe('previewContent', () => {
  const patch = '@@ -0,0 +1,1 @@\n+# From the patch\n'

  it('shows the blob read, whatever the status', () => {
    const added = fileDiff({ status: 'added', patch })
    const modified = fileDiff({ status: 'modified', patch })

    expect(previewContent(added, { content: '# Full\n', reason: null })).toEqual({ text: '# Full\n' })
    expect(previewContent(modified, { content: '# Full\n', reason: null })).toEqual({ text: '# Full\n' })
  })

  it('shows an empty blob as an empty text, not as unreadable', () => {
    expect(previewContent(fileDiff({ status: 'added', patch }), { content: '', reason: null })).toEqual({
      text: '',
    })
  })

  it('rebuilds an added file from its patch when the blob cannot be read', () => {
    const added = fileDiff({ status: 'added', patch })

    expect(previewContent(added, { content: null, reason: 'the file is not UTF-8' })).toEqual({
      text: '# From the patch\n',
    })
    expect(previewContent(added, null)).toEqual({ text: '# From the patch\n' })
  })

  it('gives the reason for a modified or renamed file whose blob cannot be read', () => {
    for (const status of ['modified', 'renamed'] as const) {
      const file = fileDiff({ status, patch })

      expect(previewContent(file, { content: null, reason: 'the file is larger than 1 MiB' }), status).toEqual({
        reason: 'the file is larger than 1 MiB',
      })
    }
  })

  it('gives a reason of its own when there is none to relay', () => {
    const modified = fileDiff({ status: 'modified', patch })

    expect(previewContent(modified, null)).toEqual({ reason: 'the content could not be read' })
    expect(previewContent(modified, { content: null, reason: null })).toEqual({
      reason: 'the content could not be read',
    })
  })
})
