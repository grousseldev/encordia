import { Route, Routes } from 'react-router'
import { NotFoundPage } from './pages/NotFoundPage.tsx'
import { SessionListPage } from './pages/SessionListPage.tsx'
import { SessionPage } from './pages/SessionPage.tsx'

// Spec #46's front routes: `/` is the session list, `/sessions/{source}/{id}`
// is one session's Agent graph (`?agent=` selects a node within it, read by
// `SessionPage` itself), anything else is "not found".
function App() {
  return (
    <Routes>
      <Route path="/" element={<SessionListPage />} />
      <Route path="/sessions/:source/:sessionId" element={<SessionPage />} />
      <Route path="*" element={<NotFoundPage />} />
    </Routes>
  )
}

export default App
