import { Link } from 'react-router'
import { projectPath } from '../lib/format'

export interface ProjectGroupHeadingProps {
  project: { id: number; name: string }
  count?: number
}

export function ProjectGroupHeading({ project, count }: ProjectGroupHeadingProps) {
  return (
    <h3 className="bg-muted/15 px-3 py-1 text-sm font-medium">
      <Link to={projectPath(project.id)} className="underline">
        {project.name} <span aria-hidden="true">↗</span>
      </Link>
      {count !== undefined && <span className="ml-1 text-muted">{`(${count})`}</span>}
    </h3>
  )
}
