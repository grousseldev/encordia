// A tab bar: one button per tab, the selected one underlined. The project
// page, the template page and the Workflow page's step panel draw theirs
// with it; which tab is open lives in the URL (`useTabParam`).

export function Tabs<T extends string>({
  tabs,
  value,
  onChange,
  className = '',
}: {
  /** Each tab and its label, in bar order. */
  tabs: [T, string][]
  value: T
  onChange: (tab: T) => void
  /** Placement of the bar in its page (margins, padding, text size). */
  className?: string
}) {
  return (
    <div role="tablist" className={`flex gap-1 border-b border-border ${className}`}>
      {tabs.map(([tab, label]) => (
        <button
          key={tab}
          type="button"
          role="tab"
          aria-selected={value === tab}
          onClick={() => onChange(tab)}
          className={`relative px-3 py-1 ${
            value === tab
              ? 'font-medium text-text after:absolute after:inset-x-0 after:-bottom-px after:h-0.5 after:bg-gradient-to-r after:from-accent-from after:to-accent-to'
              : 'text-muted hover:text-text'
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  )
}
