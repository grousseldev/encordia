/** "2 files, +5 −3": the heading of a Step diff and of a Directory diff. */
export function diffSummary(diff: {
  files: unknown[]
  additions: number
  deletions: number
}): string {
  const count = diff.files.length
  return `${count} ${count === 1 ? 'file' : 'files'}, +${diff.additions} −${diff.deletions}`
}
