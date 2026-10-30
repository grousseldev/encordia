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
