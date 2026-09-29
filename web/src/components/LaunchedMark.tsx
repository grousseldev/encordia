// A session's Launched session mark (spec #72, ADR 0004): the "launched"
// badge when the session ran in one of vibetrace's Terminals, and the
// Session name when there is one. Shared by the session tables and the
// session page header; renders nothing for a session only found on disk.

export interface LaunchedMarkProps {
  launched: boolean
  name: string | null
}

export function LaunchedMark({ launched, name }: LaunchedMarkProps) {
  return (
    <>
      {launched && (
        <span className="ml-2 rounded bg-emerald-100 px-1.5 py-0.5 text-xs text-emerald-800">
          launched
        </span>
      )}
      {name !== null && <span className="ml-2 font-medium">{name}</span>}
    </>
  )
}
