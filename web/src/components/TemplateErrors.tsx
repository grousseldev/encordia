// An invalid template's error list (milestone 5, spec #87): one row per
// error, with its line when it has one. Shown in place of the step graph.

import type { TemplateError } from '../bindings/TemplateError'
import { plural } from '../lib/format'

export function TemplateErrors({ errors }: { errors: TemplateError[] }) {
  return (
    <section>
      <h2 className="text-lg font-semibold">
        {`Invalid template · ${plural(errors.length, 'error')}`}
      </h2>
      <ul className="mt-3 flex flex-col gap-2">
        {errors.map((error, index) => (
          <li key={index} className="flex gap-3 rounded border border-red-200 bg-red-50 px-3 py-2">
            <span className="w-16 shrink-0 font-mono text-xs text-red-700">
              {error.line === null ? '' : `line ${error.line}`}
            </span>
            <span className="whitespace-pre-wrap">{error.message}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}
