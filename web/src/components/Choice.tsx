// A row of exclusive buttons, as the charts' selectors (period, stacking,
// range) are drawn.

export function Choice<T extends string>({
  label,
  options,
  value,
  onChange,
}: {
  label: string
  options: [T, string][]
  value: T
  onChange: (value: T) => void
}) {
  return (
    <div role="group" aria-label={label} className="flex items-center gap-1">
      <span className="text-muted">{label}</span>
      {options.map(([option, text]) => (
        <button
          key={option}
          type="button"
          aria-pressed={value === option}
          onClick={() => onChange(option)}
          className={`rounded border px-2 py-0.5 ${
            value === option
              ? 'border-transparent bg-accent-from text-white'
              : 'border-border hover:bg-surface-2'
          }`}
        >
          {text}
        </button>
      ))}
    </div>
  )
}
