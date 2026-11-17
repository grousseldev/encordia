// An empty list's message (spec #465): the logo at reduced opacity above the
// text, which stays the caller's, as it was.

export function EmptyState({ className = '', children }: { className?: string; children: React.ReactNode }) {
  return (
    <div className={`flex flex-col items-center gap-3 text-center ${className}`}>
      <img
        src="/encordia-logo-64.png"
        alt=""
        width={48}
        height={48}
        className="opacity-40"
      />
      <p className="text-muted">{children}</p>
    </div>
  )
}
