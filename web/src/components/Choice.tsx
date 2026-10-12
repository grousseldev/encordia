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
      <span className="text-neutral-500">{label}</span>
      {options.map(([option, text]) => (
        <button
          key={option}
          type="button"
          aria-pressed={value === option}
          onClick={() => onChange(option)}
          className={`rounded border px-2 py-0.5 ${
            value === option
              ? 'border-neutral-900 bg-neutral-900 text-white'
              : 'border-neutral-300 hover:bg-neutral-50'
          }`}
        >
          {text}
        </button>
      ))}
    </div>
  )
}
