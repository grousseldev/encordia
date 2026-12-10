// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import type { ReactNode } from 'react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it } from 'vitest'
import { ProjectGroup } from './ProjectGroup'

function group(
  defaultOpen: boolean,
  summary?: ReactNode,
  tone?: 'neutral' | 'warning',
  count?: number,
) {
  render(
    <MemoryRouter>
      <ProjectGroup
        project={{ id: 12, name: 'my-app' }}
        defaultOpen={defaultOpen}
        summary={summary}
        tone={tone}
        count={count}
      >
        <ul>
          <li>a row</li>
        </ul>
      </ProjectGroup>
    </MemoryRouter>,
  )
}

const chevron = () => screen.getByRole('button', { name: /my-app$/ })
const content = () => screen.getByText('a row').closest('div') as HTMLElement

afterEach(cleanup)

describe('ProjectGroup', () => {
  it('is open when defaultOpen is true, its rows shown', () => {
    group(true)

    expect(chevron().getAttribute('aria-expanded')).toBe('true')
    expect(chevron().getAttribute('aria-label')).toBe('Fold my-app')
    expect(content().hidden).toBe(false)
    expect(chevron().getAttribute('aria-controls')).toBe(content().id)
  })

  it('is folded when defaultOpen is false, its rows still there but hidden', () => {
    group(false)

    expect(chevron().getAttribute('aria-expanded')).toBe('false')
    expect(chevron().getAttribute('aria-label')).toBe('Unfold my-app')
    expect(content().hidden).toBe(true)
  })

  it('toggles on a click anywhere on the heading line', () => {
    group(false)

    fireEvent.click(chevron().parentElement as HTMLElement)
    expect(chevron().getAttribute('aria-expanded')).toBe('true')
    expect(content().hidden).toBe(false)

    fireEvent.click(screen.getByRole('heading', { name: 'my-app' }))
    expect(chevron().getAttribute('aria-expanded')).toBe('false')
    expect(content().hidden).toBe(true)
  })

  it('toggles exactly once on a click on the chevron', () => {
    group(false)

    fireEvent.click(chevron())
    expect(chevron().getAttribute('aria-expanded')).toBe('true')

    fireEvent.click(chevron())
    expect(chevron().getAttribute('aria-expanded')).toBe('false')
  })

  it('does not toggle on a click on the project link, which only navigates', () => {
    group(false)

    const link = screen.getByRole('link', { name: 'my-app' })
    expect(link.getAttribute('href')).toBe('/projects/12')
    fireEvent.click(link)

    expect(chevron().getAttribute('aria-expanded')).toBe('false')
    expect(content().hidden).toBe(true)
  })

  it('tints the heading line by tone, neutral by default', () => {
    group(true)
    expect(chevron().parentElement?.className).toContain('bg-surface-2')
    expect(chevron().parentElement?.className).not.toContain('bg-warning/10')
    cleanup()

    group(true, undefined, 'warning')
    expect(chevron().parentElement?.className).toContain('bg-warning/10')
    expect(chevron().parentElement?.className).not.toContain('bg-surface-2')
  })

  it('draws the heading line separator only while open', () => {
    group(true)
    expect(chevron().parentElement?.className).toContain('border-b')

    fireEvent.click(chevron())
    expect(chevron().parentElement?.className).not.toContain('border-b')
  })

  it('shows the count as a pill next to the project name, only when given', () => {
    group(true, undefined, undefined, 3)
    expect(screen.getByRole('heading').textContent).toBe('my-app (3)')
    expect(screen.getByText('3').className).toContain('rounded-full')
    cleanup()

    group(true)
    expect(screen.getByRole('heading').textContent).toBe('my-app')
  })

  it('shows the summary only while folded', () => {
    group(true, <span>the summary</span>)
    expect(screen.queryByText('the summary')).toBeNull()

    fireEvent.click(chevron())
    expect(screen.getByText('the summary')).toBeTruthy()

    fireEvent.click(chevron())
    expect(screen.queryByText('the summary')).toBeNull()
  })
})
