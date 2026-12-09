export interface ProjectRef {
  id: number
  name: string
}

export interface ProjectGroup<T> {
  project: ProjectRef
  rows: T[]
}

/** Groups rows by project, groups in the order their project first appears,
 * rows in their given order inside a group. */
export function groupByProject<T>(rows: T[], projectOf: (row: T) => ProjectRef): ProjectGroup<T>[] {
  const groups: ProjectGroup<T>[] = []
  for (const row of rows) {
    const project = projectOf(row)
    const group = groups.find((g) => g.project.id === project.id)
    if (group === undefined) groups.push({ project, rows: [row] })
    else group.rows.push(row)
  }
  return groups
}
