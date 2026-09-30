import { Route, Routes } from 'react-router'
import { useLiveSync } from './lib/live.ts'
import { Layout } from './pages/Layout.tsx'
import { NotFoundPage } from './pages/NotFoundPage.tsx'
import { ProjectListPage } from './pages/ProjectListPage.tsx'
import { ProjectPage } from './pages/ProjectPage.tsx'
import { SessionListPage } from './pages/SessionListPage.tsx'
import { SessionPage } from './pages/SessionPage.tsx'
import { TemplatePage } from './pages/TemplatePage.tsx'
import { TerminalPage } from './pages/TerminalPage.tsx'

// Spec #63's, #72's and #87's front routes: `/` is the project list,
// `/projects/{id}` one project's page (a numeric id or `none`),
// `/projects/{id}/templates/{name}` one template's step graph,
// `/sessions` the flat session list, `/sessions/{source}/{id}` one
// session's Agent graph (`?agent=` selects a node within it, read by
// `SessionPage` itself), `/terminals/{id}` a Terminal's control screen,
// anything else is "not found". `Layout` frames them all with the
// navigation header (and swaps the page for "Not authorized" after a
// `401`). `useLiveSync` (spec #50) opens the app's one `/api/events`
// `EventSource` here, so it lives for as long as the app does,
// independent of which route is on screen.
function App() {
  useLiveSync()
  return (
    <Routes>
      <Route element={<Layout />}>
        <Route path="/" element={<ProjectListPage />} />
        <Route path="/projects/:projectId" element={<ProjectPage />} />
        <Route path="/projects/:projectId/templates/:name" element={<TemplatePage />} />
        <Route path="/sessions" element={<SessionListPage />} />
        <Route path="/sessions/:source/:sessionId" element={<SessionPage />} />
        <Route path="/terminals/:terminalId" element={<TerminalPage />} />
        <Route path="*" element={<NotFoundPage />} />
      </Route>
    </Routes>
  )
}

export default App
