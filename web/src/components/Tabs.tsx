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
    <div role="tablist" className={`flex gap-1 border-b border-neutral-200 ${className}`}>
      {tabs.map(([tab, label]) => (
        <button
          key={tab}
          type="button"
          role="tab"
          aria-selected={value === tab}
          onClick={() => onChange(tab)}
          className={`-mb-px border-b-2 px-3 py-1 ${
            value === tab
              ? 'border-neutral-900 font-medium'
              : 'border-transparent text-neutral-500 hover:text-neutral-900'
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  )
}
