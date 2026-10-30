import { describe, expect, it } from 'vitest'
import { directoryDiff, fileDiff } from '../test-data'
import { splitUntracked } from './untrackedFiles'

describe('splitUntracked', () => {
  it('files an added file named untracked apart and keeps the others tracked, with their totals', () => {
    const edited = fileDiff({ path: 'src/lib.rs', additions: 2, deletions: 1 })
    const staged = fileDiff({ path: 'staged.txt', status: 'added', additions: 4, deletions: 0 })
    const scratch = fileDiff({ path: 'scratch.txt', status: 'added', additions: 3, deletions: 0 })
    const diff = directoryDiff({ untracked: ['scratch.txt'] }, [edited, staged, scratch])

    expect(splitUntracked(diff)).toEqual({
      tracked: { files: [edited, staged], additions: 6, deletions: 1 },
      untracked: { files: [scratch], additions: 3, deletions: 0 },
    })
  })

  it('keeps a rename to an untracked path among the tracked files', () => {
    const renamed = fileDiff({
      path: 'new.txt',
      old_path: 'old.txt',
      status: 'renamed',
      additions: 0,
      deletions: 0,
    })
    const diff = directoryDiff({ untracked: ['new.txt'] }, [renamed])

    expect(splitUntracked(diff)).toEqual({
      tracked: { files: [renamed], additions: 0, deletions: 0 },
      untracked: { files: [], additions: 0, deletions: 0 },
    })
  })

  it('files an untracked binary file with the untracked ones', () => {
    const image = fileDiff({
      path: 'logo.png',
      status: 'added',
      binary: true,
      additions: 0,
      deletions: 0,
      patch: '',
    })
    const diff = directoryDiff({ untracked: ['logo.png'] }, [image])

    expect(splitUntracked(diff)).toEqual({
      tracked: { files: [], additions: 0, deletions: 0 },
      untracked: { files: [image], additions: 0, deletions: 0 },
    })
  })
})
