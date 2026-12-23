// The fixed line that replaces the working-directory choice when the
// template has a Start ref (`start_from`, spec #636): the Workflow always
// runs in a Workflow worktree created there.

export function WorktreeFromLine({ startFrom }: { startFrom: string }) {
  return (
    <p className="text-sm">
      Workflow worktree from <code className="font-mono">{startFrom}</code>
    </p>
  )
}
