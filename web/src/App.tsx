import { Route, Routes } from 'react-router'
import { useLiveSync } from './lib/live.ts'
import { NotFoundPage } from './pages/NotFoundPage.tsx'
import { SessionListPage } from './pages/SessionListPage.tsx'
import { SessionPage } from './pages/SessionPage.tsx'

// Spec #46's front routes: `/` is the session list, `/sessions/{source}/{id}`
// is one session's Agent graph (`?agent=` selects a node within it, read by
// `SessionPage` itself), anything else is "not found". `useLiveSync` (spec
// #50) opens the app's one `/api/events` `EventSource` here, so it lives for
// as long as the app does, independent of which route is on screen.
function App() {
  useLiveSync()
  return (
    <Routes>
      <Route path="/" element={<SessionListPage />} />
      <Route path="/sessions/:source/:sessionId" element={<SessionPage />} />
      <Route path="*" element={<NotFoundPage />} />
    </Routes>
  )
}

export default App
