import { useParams } from 'react-router'

// Scaffold for `/sessions/{source}/{sessionId}`: the Agent graph and the
// detail panel (spec #46) land with the tickets that add the graph model
// and the selection logic.
export function SessionPage() {
  const { source, sessionId } = useParams<{ source: string; sessionId: string }>()

  return (
    <main className="mx-auto max-w-3xl p-8">
      <p className="text-neutral-500">
        Session {sessionId} ({source})
      </p>
    </main>
  )
}
