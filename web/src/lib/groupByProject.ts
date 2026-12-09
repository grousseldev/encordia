export interface ProjectGroup<T, P> {
  project: P
  rows: T[]
}

/** Groups rows by project, groups in the order their project first appears,
 * rows in their given order inside a group. */
export function groupByProject<T, P extends { id: number }>(
  rows: T[],
  projectOf: (row: T) => P,
): ProjectGroup<T, P>[] {
  const groups: ProjectGroup<T, P>[] = []
  for (const row of rows) {
    const project = projectOf(row)
    const group = groups.find((g) => g.project.id === project.id)
    if (group === undefined) groups.push({ project, rows: [row] })
    else group.rows.push(row)
  }
  return groups
}
