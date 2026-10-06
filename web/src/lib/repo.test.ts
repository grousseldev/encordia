import { describe, expect, it } from 'vitest'
import { repoSyncLabel } from '../lib/repo'

const base = { branch: 'main', upstream: 'origin/main', ahead: 0, behind: 0, dirty: false }

describe('repoSyncLabel', () => {
  it.each([
    [base, 'up to date'],
    [{ ...base, ahead: 2 }, '2 ahead'],
    [{ ...base, ahead: 1, behind: 3, dirty: true }, '1 ahead, 3 behind, uncommitted changes'],
    [{ ...base, upstream: null }, 'no upstream'],
  ])('%j -> %s', (status, label) => {
    expect(repoSyncLabel(status)).toBe(label)
  })
})
