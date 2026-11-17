// A valid template's Template warnings (milestone 6i, spec #314): an amber
// notice above the steps, one row per warning with its line. Nothing is
// refused because of a warning; the notice only says what to migrate.

import type { TemplateWarning } from '../bindings/TemplateWarning'

export function TemplateWarnings({ warnings }: { warnings: TemplateWarning[] }) {
  if (warnings.length === 0) return null
  return (
    <section
      role="note"
      className="mx-4 mt-3 shrink-0 rounded border border-warning/40 bg-warning/10 px-3 py-2 text-sm text-warning"
    >
      <p>
        This template uses the deprecated step <code>input</code>. Declare each question in a
        top-level <code>inputs</code> list and write its <code>{'{{id}}'}</code> in the prompt.
      </p>
      <ul className="mt-2 flex flex-col gap-1">
        {warnings.map((warning, index) => (
          <li key={index} className="flex gap-3">
            <span className="w-16 shrink-0 font-mono text-xs">
              {warning.line === null ? '' : `line ${warning.line}`}
            </span>
            <span className="whitespace-pre-wrap">{warning.message}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}
