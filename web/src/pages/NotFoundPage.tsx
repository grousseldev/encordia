import { Link } from 'react-router'
import { useDocumentTitle } from '../lib/useDocumentTitle'

// Catch-all for a path that matches none of the front's routes (spec #46).
export function NotFoundPage() {
  useDocumentTitle(['Page not found'])
  return (
    <main className="mx-auto max-w-3xl p-8">
      <h1 className="text-2xl font-semibold">Page not found</h1>
      <p className="mt-2">
        <Link to="/projects" className="underline">
          Back to the project list
        </Link>
      </p>
    </main>
  )
}
