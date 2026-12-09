import { describe, expect, it } from 'vitest'
import { groupByProject } from './groupByProject'

const A = { id: 1, name: 'a' }
const B = { id: 2, name: 'b' }

describe('groupByProject', () => {
  it('groups rows A, B, A into [A: 1, 3] then [B: 2], in first-appearance order', () => {
    const rows = [
      { n: 1, project: A },
      { n: 2, project: B },
      { n: 3, project: A },
    ]
    const groups = groupByProject(rows, (r) => r.project)
    expect(groups.map((g) => [g.project.id, g.rows.map((r) => r.n)])).toEqual([
      [1, [1, 3]],
      [2, [2]],
    ])
  })

  it('gives no group for no row', () => {
    expect(groupByProject([], () => A)).toEqual([])
  })
})
