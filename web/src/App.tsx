import { Route, Routes } from 'react-router'
import { useLiveSync } from './lib/live.ts'
import { HomePage } from './pages/HomePage.tsx'
import { Layout } from './pages/Layout.tsx'
import { NotFoundPage } from './pages/NotFoundPage.tsx'
import { ProjectListPage } from './pages/ProjectListPage.tsx'
import { ProjectPage } from './pages/ProjectPage.tsx'
import { SessionListPage } from './pages/SessionListPage.tsx'
import { SessionPage } from './pages/SessionPage.tsx'
import { TemplatePage } from './pages/TemplatePage.tsx'
import { TerminalPage } from './pages/TerminalPage.tsx'
import { TriggerPage } from './pages/TriggerPage.tsx'
import { WorkflowPage } from './pages/WorkflowPage.tsx'

// Spec #63's, #72's, #87's, #97's and #344's front routes: `/` is the Home,
// `/projects` the project list (`?hidden=1` shows the hidden ones),
// `/projects/{id}` one project's page (a numeric id or `none`),
// `/projects/{id}/templates/{name}` one template's step graph,
// `/projects/{id}/triggers/{name}` one trigger's Firings and failures,
// `/workflows/{id}` one Workflow's graph with its steps' statuses,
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
        <Route path="/" element={<HomePage />} />
        <Route path="/projects" element={<ProjectListPage />} />
        <Route path="/projects/:projectId" element={<ProjectPage />} />
        <Route path="/projects/:projectId/templates/:name" element={<TemplatePage />} />
        <Route path="/projects/:projectId/triggers/:name" element={<TriggerPage />} />
        <Route path="/sessions" element={<SessionListPage />} />
        <Route path="/sessions/:source/:sessionId" element={<SessionPage />} />
        <Route path="/workflows/:workflowId" element={<WorkflowPage />} />
        <Route path="/terminals/:terminalId" element={<TerminalPage />} />
        <Route path="*" element={<NotFoundPage />} />
      </Route>
    </Routes>
  )
}

export default App
