// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it } from 'vitest'
import { inProgressWorkflowRow } from '../test-data'
import { HomeWorkflows } from './HomeWorkflows'

afterEach(cleanup)

describe('HomeWorkflows folding', () => {
  it('sums up the statuses of a folded group as dots with counts, and drops them when unfolded', () => {
    const app = { id: 12, name: 'my-app' }
    render(
      <MemoryRouter>
        <HomeWorkflows
          workflows={[
            inProgressWorkflowRow({ id: 1, status: 'waiting', project: app }),
            inProgressWorkflowRow({ id: 2, status: 'running', project: app }),
            inProgressWorkflowRow({ id: 3, status: 'waiting', project: app }),
          ]}
        />
      </MemoryRouter>,
    )
    expect(screen.queryAllByRole('img')).toHaveLength(0)

    fireEvent.click(screen.getByRole('button', { name: 'Fold my-app' }))

    const heading = screen.getByRole('heading', { name: /my-app/ }).parentElement as HTMLElement
    const dots = within(heading).getAllByRole('img')
    expect(dots.map((dot) => dot.getAttribute('aria-label'))).toEqual(['running', 'waiting'])
    expect(dots.map((dot) => dot.parentElement?.textContent)).toEqual(['1', '2'])

    fireEvent.click(screen.getByRole('button', { name: 'Unfold my-app' }))
    expect(screen.queryAllByRole('img')).toHaveLength(0)
  })
})
