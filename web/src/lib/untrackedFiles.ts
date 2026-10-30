// The split of a Directory diff's files into tracked and untracked (spec
// #326), with each group's totals.

import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { FileDiff } from '../bindings/FileDiff'

/** Some files of a Directory diff and the sums of their lines, the shape
 * `diffSummary` reads. */
export interface FileGroup {
  files: FileDiff[]
  additions: number
  deletions: number
}

/** The files of a Directory diff split in two: the untracked ones (status
 * `added` and a path the server lists in `untracked`; a rename to an
 * untracked path stays tracked, a binary file goes where its path says) and
 * the tracked changes. */
export function splitUntracked(diff: Pick<DirectoryDiff, 'files' | 'untracked'>): {
  tracked: FileGroup
  untracked: FileGroup
} {
  const untrackedPaths = new Set(diff.untracked)
  const isUntracked = (file: FileDiff) => file.status === 'added' && untrackedPaths.has(file.path)
  return {
    tracked: group(diff.files.filter((file) => !isUntracked(file))),
    untracked: group(diff.files.filter(isUntracked)),
  }
}

function group(files: FileDiff[]): FileGroup {
  return {
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
  }
}
