// The working directory a launch runs in (spec #72, #97): the project root
// or one of its worktrees, never a free path. Shared by the "New session"
// and the "Run" forms, which own the chosen value. "New session" adds its
// own choice after them (`children`, ADR 0029).

import type { ReactNode } from 'react'
import type { Worktree } from '../bindings/Worktree'

export interface CwdSelectProps {
  /** The project's root: the first choice. */
  root: string
  worktrees: Worktree[]
  value: string
  onChange: (cwd: string) => void
  className: string
  /** Further `<option>`s, after the worktrees. */
  children?: ReactNode
}

export function CwdSelect({ root, worktrees, value, onChange, className, children }: CwdSelectProps) {
  return (
    <select value={value} onChange={(event) => onChange(event.target.value)} className={className}>
      <option value={root}>{`${root} (project root)`}</option>
      {worktrees.map((worktree) => (
        <option key={worktree.path} value={worktree.path}>
          {`${worktree.path} (worktree ${worktree.name})`}
        </option>
      ))}
      {children}
    </select>
  )
}
