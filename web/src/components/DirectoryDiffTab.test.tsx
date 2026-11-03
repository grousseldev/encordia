import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import { directoryDiff, fileDiff } from '../test-data'
import { DirectoryDiffTab } from './DirectoryDiffTab'

function render(diff: DirectoryDiff): string {
  return renderToStaticMarkup(
    <DirectoryDiffTab
      diff={{
        status: 'ready',
        diff,
        base: 'head',
        onSelectBase: () => {},
        refreshing: false,
        refresh: () => {},
      }}
    />,
  )
}

const edited = fileDiff({ path: 'src/main.rs', additions: 2, deletions: 1 })
const scratch = fileDiff({ path: 'scratch.txt', status: 'added', additions: 5, deletions: 0 })
const logo = fileDiff({
  path: 'logo.png',
  status: 'added',
  binary: true,
  additions: 0,
  deletions: 0,
  patch: '',
})

describe('DirectoryDiffTab, the base switch', () => {
  function renderWith(showBases?: boolean): string {
    return renderToStaticMarkup(
      <DirectoryDiffTab
        diff={{
          status: 'ready',
          diff: directoryDiff({ untracked: ['scratch.txt'] }, [edited, scratch]),
          base: 'head',
          onSelectBase: () => {},
          refreshing: false,
          refresh: () => {},
        }}
        showBases={showBases}
      />,
    )
  }

  it('shows the bases by default', () => {
    expect(renderWith()).toContain('aria-pressed="true"')
    expect(renderWith()).toContain('>Uncommitted<')
  })

  it('can hide the switch and keeps all the rest', () => {
    const markup = renderWith(false)

    expect(markup).not.toContain('aria-pressed')
    expect(markup).not.toContain('>Uncommitted<')
    expect(markup).toContain('/Users/demo/code/my-app')
    expect(markup).toContain('Against HEAD (0123456)')
    expect(markup).toContain('Branch is not offered: the Branch base is not available yet')
    expect(markup).toContain('Refresh')
    expect(markup).toContain('not only this session')
    expect(markup).toContain('Untracked (1)')
    expect(markup).toContain('1 file, +2 −1')
  })
})

describe('DirectoryDiffTab, untracked files', () => {
  it('lists the tracked files first, then a collapsed Untracked section with its count and totals', () => {
    const markup = render(directoryDiff({ untracked: ['scratch.txt', 'logo.png'] }, [edited, scratch, logo]))

    expect(markup.indexOf('src/main.rs')).toBeGreaterThan(-1)
    expect(markup.indexOf('src/main.rs')).toBeLessThan(markup.indexOf('Untracked (2)'))
    expect(markup.indexOf('Untracked (2)')).toBeLessThan(markup.indexOf('scratch.txt'))
    const section = /<details([^>]*)><summary[^>]*><span[^>]*>Untracked \(2\)/.exec(markup)
    expect(section).not.toBeNull()
    expect(section?.[1]).not.toMatch(/\bopen\b/)
    expect(markup).toMatch(/Untracked \(2\)[\s\S]*\+5 −0/)
  })

  it('badges each untracked file and keeps "binary" for an untracked binary file', () => {
    const markup = render(directoryDiff({ untracked: ['scratch.txt', 'logo.png'] }, [scratch, logo]))

    expect(markup.match(/>untracked</g)).toHaveLength(2)
    expect(markup).toContain('>binary<')
  })

  it('counts the tracked files only in the header summary', () => {
    const markup = render(directoryDiff({ untracked: ['scratch.txt'] }, [edited, scratch]))

    expect(markup).toContain('1 file, +2 −1')
    expect(markup).not.toContain('2 files')
  })

  it('says there are no tracked changes, then shows the Untracked section', () => {
    const markup = render(directoryDiff({ untracked: ['scratch.txt'] }, [scratch]))

    expect(markup).toContain('No tracked changes against HEAD (0123456).')
    expect(markup).not.toContain('No changes')
    expect(markup.indexOf('No tracked changes')).toBeLessThan(markup.indexOf('Untracked (1)'))
  })

  it('has no Untracked section, and the plain "No changes" message, without untracked files', () => {
    const markup = render(directoryDiff({}, []))

    expect(markup).toContain('No changes against HEAD (0123456).')
    expect(markup).not.toContain('Untracked')
  })
})

describe('DirectoryDiffTab, Markdown preview', () => {
  function renderWithBlobs(diff: DirectoryDiff, withBlobs = true): string {
    return renderToStaticMarkup(
      <DirectoryDiffTab
        diff={{
          status: 'ready',
          diff,
          base: 'head',
          onSelectBase: () => {},
          refreshing: false,
          refresh: () => {},
        }}
        loadBlob={withBlobs ? () => Promise.resolve({ content: '# Full\n', reason: null }) : undefined}
      />,
    )
  }
  const previews = (markup: string) => markup.match(/>Preview<\/button>/g)?.length ?? 0

  it('is on an added, a modified and a renamed .md among the tracked files', () => {
    const files = (['added', 'modified', 'renamed'] as const).map((status) =>
      fileDiff({ path: `${status}.md`, status }),
    )

    expect(previews(renderWithBlobs(directoryDiff({}, files)))).toBe(3)
  })

  it('is on an untracked .md, in the Untracked section', () => {
    const markup = renderWithBlobs(
      directoryDiff({ untracked: ['notes.md', 'scratch.txt'] }, [
        fileDiff({ path: 'notes.md', status: 'added' }),
        scratch,
      ]),
    )

    const section = markup.slice(markup.indexOf('Untracked (2)'))
    expect(previews(section)).toBe(1)
    expect(previews(markup.slice(0, markup.indexOf('Untracked (2)')))).toBe(0)
  })

  it('is absent from a deleted .md, a binary .md, a .txt and a .mdx', () => {
    const files = [
      fileDiff({ path: 'gone.md', status: 'deleted' }),
      fileDiff({ path: 'img.md', binary: true, additions: 0, deletions: 0, patch: '' }),
      fileDiff({ path: 'notes.txt' }),
      fileDiff({ path: 'page.mdx' }),
    ]

    expect(previews(renderWithBlobs(directoryDiff({}, files)))).toBe(0)
  })

  it('is not offered when the tab has no way to load a blob', () => {
    const markup = renderWithBlobs(directoryDiff({}, [fileDiff({ path: 'plan.md' })]), false)

    expect(previews(markup)).toBe(0)
  })
})
