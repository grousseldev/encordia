// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeAll, describe, expect, it } from 'vitest'
import type { ContextEntry } from '../bindings/ContextEntry'
import type { ProjectContext } from '../bindings/ProjectContext'
import { ProjectContextTab } from './ProjectContextTab'

const entry = (over: Partial<ContextEntry>): ContextEntry => ({
  file_name: '2026-03-01-x.md',
  title: 'X',
  date: '2026-03-01',
  kind: 'change',
  milestone: null,
  refs: [],
  areas: [],
  body: 'Body of X',
  front_matter: true,
  too_large: false,
  ...over,
})

const CONTEXT: ProjectContext = {
  installed: true,
  state: '# Current state\n\nAll **good**.',
  tools: 'Use `cargo test`.',
  entries: [
    entry({ file_name: 'a.md', title: 'Parser rewrite', kind: 'change', areas: ['core', 'web'], body: 'Rewrote the parser' }),
    entry({ file_name: 'b.md', title: 'Read only API', kind: 'adr', areas: ['api'], body: 'Decided: no writes' }),
    entry({ file_name: 'c.md', title: 'Loose notes', kind: null, front_matter: false, body: 'raw notes' }),
  ],
  freshness: { generated: new Date(Date.now() - 3 * 3600 * 1000).toISOString(), workflows_done_since: 2 },
}

function renderTab(context: ProjectContext | null) {
  render(
    <MemoryRouter>
      <ProjectContextTab projectId={4} context={context} error={null} />
    </MemoryRouter>,
  )
}

const listed = () => screen.queryAllByRole('listitem').map((item) => item.textContent ?? '')

// jsdom has no ResizeObserver, which the side panel uses.
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})

afterEach(() => {
  cleanup()
  window.localStorage.clear()
})

describe('the Project context tab', () => {
  it('renders state.md as Markdown and keeps Tools collapsed', () => {
    renderTab(CONTEXT)

    expect(screen.getByText('good').tagName).toBe('STRONG')
    const tools = screen.getByText('Tools').closest('details')
    expect(tools?.open).toBe(false)
  })

  it('lists the entries with their kind, areas and a badge when there is no front matter', () => {
    renderTab(CONTEXT)

    expect(listed()).toHaveLength(3)
    expect(screen.getByText('core, web')).toBeTruthy()
    expect(screen.getAllByText('no front matter')).toHaveLength(1)
  })

  it('filters by kind', () => {
    renderTab(CONTEXT)

    fireEvent.change(screen.getByLabelText('Kind'), { target: { value: 'adr' } })

    expect(listed()).toHaveLength(1)
    expect(listed()[0]).toContain('Read only API')
  })

  it('combines the areas filter with AND, through the Areas dropdown', () => {
    renderTab(CONTEXT)
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0)

    fireEvent.click(screen.getByRole('button', { name: 'Areas' }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'core' }))
    expect(listed()).toHaveLength(1)
    expect(screen.getByRole('button', { name: 'Areas (1)' })).toBeTruthy()
    fireEvent.click(screen.getByRole('checkbox', { name: 'api' }))
    expect(screen.getByText('No entry matches these filters.')).toBeTruthy()
    fireEvent.click(screen.getByRole('checkbox', { name: 'core' }))
    expect(listed()[0]).toContain('Read only API')
  })

  describe('the filter badges', () => {
    it('show no row without a filter', () => {
      renderTab(CONTEXT)

      expect(screen.queryByRole('button', { name: /^(Remove|Clear)/ })).toBeNull()
    })

    it('appear for each filter and their × removes just that one', () => {
      renderTab(CONTEXT)
      fireEvent.change(screen.getByLabelText('Kind'), { target: { value: 'change' } })
      fireEvent.click(screen.getByRole('button', { name: 'Areas' }))
      fireEvent.click(screen.getByRole('checkbox', { name: 'core' }))
      fireEvent.click(screen.getByRole('checkbox', { name: 'web' }))
      fireEvent.change(screen.getByLabelText('Search entries'), { target: { value: 'parser' } })

      expect(screen.getByText('Kind: change')).toBeTruthy()
      expect(screen.getByText('Area: core')).toBeTruthy()
      expect(screen.getByText('Area: web')).toBeTruthy()
      expect(screen.getByText('Search: "parser"')).toBeTruthy()

      fireEvent.click(screen.getByRole('button', { name: 'Remove the area core' }))
      expect(screen.queryByText('Area: core')).toBeNull()
      expect(screen.getByText('Area: web')).toBeTruthy()
      fireEvent.click(screen.getByRole('button', { name: 'Remove the kind filter' }))
      expect(screen.queryByText('Kind: change')).toBeNull()
      expect((screen.getByLabelText('Kind') as HTMLSelectElement).value).toBe('')
      fireEvent.click(screen.getByRole('button', { name: 'Clear the search' }))
      expect((screen.getByLabelText('Search entries') as HTMLInputElement).value).toBe('')
      expect(screen.getByText('Area: web')).toBeTruthy()
    })

    it('offer Clear all from two filters on, and it resets every filter', () => {
      renderTab(CONTEXT)
      fireEvent.change(screen.getByLabelText('Kind'), { target: { value: 'adr' } })
      expect(screen.queryByRole('button', { name: 'Clear all' })).toBeNull()
      fireEvent.change(screen.getByLabelText('Search entries'), { target: { value: 'writes' } })

      fireEvent.click(screen.getByRole('button', { name: 'Clear all' }))

      expect(listed()).toHaveLength(3)
      expect((screen.getByLabelText('Kind') as HTMLSelectElement).value).toBe('')
      expect((screen.getByLabelText('Search entries') as HTMLInputElement).value).toBe('')
      expect(screen.queryByText('Kind: adr')).toBeNull()
      expect(screen.queryByRole('button', { name: 'Clear all' })).toBeNull()
    })
  })

  it('searches the title and the body', () => {
    renderTab(CONTEXT)
    const search = screen.getByLabelText('Search entries')

    fireEvent.change(search, { target: { value: 'NO WRITES' } })
    expect(listed()).toHaveLength(1)
    expect(listed()[0]).toContain('Read only API')
    fireEvent.change(search, { target: { value: 'parser' } })
    expect(listed()[0]).toContain('Parser rewrite')
  })

  describe('the entries panel', () => {
    it('is open by default, and the toggle hides and shows it', () => {
      renderTab(CONTEXT)
      const toggle = screen.getByRole('button', { name: 'Hide entries' })
      expect(toggle.getAttribute('aria-expanded')).toBe('true')
      expect(document.getElementById(toggle.getAttribute('aria-controls') ?? '')).not.toBeNull()

      fireEvent.click(toggle)

      expect(listed()).toHaveLength(0)
      expect(screen.queryByText('Entries')).toBeNull()
      expect(screen.getByText('good')).toBeTruthy()
      expect(screen.getByRole('button', { name: 'Show entries' }).getAttribute('aria-expanded')).toBe('false')

      fireEvent.click(screen.getByRole('button', { name: 'Show entries' }))

      expect(listed()).toHaveLength(3)
    })

    it('keeps its choice in localStorage', () => {
      renderTab(CONTEXT)
      fireEvent.click(screen.getByRole('button', { name: 'Hide entries' }))
      expect(window.localStorage.getItem('encordia.contextEntriesOpen')).toBe('false')
      cleanup()

      renderTab(CONTEXT)

      expect(screen.getByRole('button', { name: 'Show entries' })).toBeTruthy()
      expect(listed()).toHaveLength(0)
    })

    it('is closed by default on a narrow screen', () => {
      const original = window.matchMedia
      window.matchMedia = (() => ({ matches: false })) as unknown as typeof window.matchMedia
      try {
        renderTab(CONTEXT)
        expect(screen.getByRole('button', { name: 'Show entries' })).toBeTruthy()
      } finally {
        window.matchMedia = original
      }
    })
  })

  it('opens an entry with its body rendered as Markdown', () => {
    renderTab(CONTEXT)
    expect(screen.queryByText('Rewrote the parser')).toBeNull()

    fireEvent.click(screen.getByRole('button', { name: /Parser rewrite/ }))
    expect(screen.getByText('Rewrote the parser')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: /Parser rewrite/ }))
    expect(screen.queryByText('Rewrote the parser')).toBeNull()
  })

  describe('a link of state.md', () => {
    const withState = (state: string): ProjectContext => ({ ...CONTEXT, state })

    it('to an entry filters the list on it, opens it, and the chip clears the filter', () => {
      renderTab(withState('See [Read only API](entries/b.md) and [web](https://example.com/x).'))
      fireEvent.change(screen.getByLabelText('Kind'), { target: { value: 'change' } })
      fireEvent.click(screen.getByRole('button', { name: 'Areas' }))
      fireEvent.click(screen.getByRole('checkbox', { name: 'core' }))

      fireEvent.click(screen.getByRole('link', { name: 'Read only API' }))

      expect(listed()).toHaveLength(1)
      expect(listed()[0]).toContain('Read only API')
      expect(screen.getByText('Decided: no writes')).toBeTruthy()
      expect((screen.getByLabelText('Kind') as HTMLSelectElement).value).toBe('')
      expect(screen.getByText(/Entry: Read only API/)).toBeTruthy()

      fireEvent.click(screen.getByRole('button', { name: 'Clear the entry filter' }))

      expect(listed()).toHaveLength(3)
      expect(screen.queryByText(/Entry: Read only API/)).toBeNull()
    })

    it('to an entry reopens a closed panel on that entry', () => {
      renderTab(withState('See [Read only API](entries/b.md).'))
      fireEvent.click(screen.getByRole('button', { name: 'Hide entries' }))

      fireEvent.click(screen.getByRole('link', { name: 'Read only API' }))

      expect(screen.getByRole('button', { name: 'Hide entries' })).toBeTruthy()
      expect(listed()).toHaveLength(1)
      expect(screen.getByText('Decided: no writes')).toBeTruthy()
    })

    it('to a file that is not an entry changes nothing', () => {
      renderTab(withState('[gone](entries/zzz.md) and [other](../README.md)'))

      fireEvent.click(screen.getByRole('link', { name: 'gone' }))
      fireEvent.click(screen.getByRole('link', { name: 'other' }))

      expect(listed()).toHaveLength(3)
      expect(screen.queryByRole('button', { name: 'Clear the entry filter' })).toBeNull()
    })

    it('to an external page still opens in a new tab', () => {
      renderTab(withState('[web](https://example.com/x)'))

      const link = screen.getByRole('link', { name: 'web' })

      expect(link.getAttribute('target')).toBe('_blank')
    })
  })

  it('shows the freshness line, and links the refresh message to the Overview tab', () => {
    renderTab(CONTEXT)

    const line = screen.getByText(/^Generated .*\d{4}.* \(3 hours ago\) · 2 Workflows done since$/)
    expect(line.getAttribute('title')).not.toBeNull()
    expect(screen.getByText(/Run the dedicated workflow to trigger the refresh of the context/)).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Overview' }).getAttribute('href')).toBe('/projects/4')
    expect(screen.queryByRole('button', { name: /refresh/i })).toBeNull()
  })

  it('says the freshness is unknown when state.md has no generated time', () => {
    renderTab({ ...CONTEXT, freshness: { generated: null, workflows_done_since: null } })

    expect(screen.getByText(/Freshness unknown/)).toBeTruthy()
  })

  it('shows an empty state linking to the guide when no context is installed', () => {
    renderTab({ ...CONTEXT, installed: false, state: null, tools: null, entries: [] })

    const link = screen.getByRole('link', { name: /guide/ })
    expect(link.getAttribute('href')).toContain('docs/guide.md#project-context')
    expect(screen.queryByText('Entries')).toBeNull()
  })
})
