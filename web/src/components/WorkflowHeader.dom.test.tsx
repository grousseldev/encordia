// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { WorkflowDetail } from '../bindings/WorkflowDetail'
import { cdCommand } from '../lib/cdCommand'
import { workflowDetail } from '../test-data'
import { WorkflowHeader } from './WorkflowHeader'

const CWD = '/Users/demo/Library/Application Support/vibetrace/workflow-worktrees/1/20261104-101500-a1b2'

function renderHeader(status: WorkflowDetail['status'] = 'running') {
  return render(
    <MemoryRouter>
      <WorkflowHeader
        workflow={workflowDetail({ status, cwd: CWD })}
        projectLabel="my-app"
        stop={{ pending: false, error: null, onStop: () => {} }}
        resume={{ pending: false, error: null, onResume: () => {} }}
        cancel={{ pending: false, error: null, onCancel: async () => true, onReset: () => {} }}
      />
      <p data-testid="outside">elsewhere</p>
    </MemoryRouter>,
  )
}

function trigger(): HTMLElement {
  return screen.getByRole('button', { name: 'Copy cd command' })
}

afterEach(cleanup)

describe('WorkflowHeader, the Directory command popover', () => {
  it('opens on a click on the button and shows the Directory command of the Workflow directory', () => {
    renderHeader()
    expect(trigger().getAttribute('aria-expanded')).toBe('false')
    expect(screen.queryByRole('dialog')).toBeNull()

    fireEvent.click(trigger())

    expect(trigger().getAttribute('aria-expanded')).toBe('true')
    const popover = screen.getByRole('dialog', { name: 'Copy cd command' })
    expect(popover.getAttribute('aria-modal')).toBeNull()
    expect(trigger().getAttribute('aria-controls')).toBe(popover.id)
    const line = screen.getByTitle(cdCommand(CWD))
    expect(line.textContent).toBe(
      "cd '/Users/demo/Library/Application Support/vibetrace/workflow-worktrees/1/20261104-101500-a1b2'",
    )
    expect(popover.contains(line)).toBe(true)
  })

  it('leaves the focus on the button when it opens', () => {
    renderHeader()
    trigger().focus()

    fireEvent.click(trigger())

    expect(document.activeElement).toBe(trigger())
  })

  it('closes on Escape and gives the focus back to the button', () => {
    renderHeader()
    fireEvent.click(trigger())
    screen.getByRole('dialog').focus()

    fireEvent.keyDown(document, { key: 'Escape' })

    expect(screen.queryByRole('dialog')).toBeNull()
    expect(trigger().getAttribute('aria-expanded')).toBe('false')
    expect(document.activeElement).toBe(trigger())
  })

  it('closes on a pointerdown outside', () => {
    renderHeader()
    fireEvent.click(trigger())

    fireEvent.pointerDown(screen.getByTestId('outside'))

    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('stays open on a pointerdown or a click inside the popover', () => {
    renderHeader()
    fireEvent.click(trigger())
    const line = screen.getByTitle(cdCommand(CWD))

    fireEvent.pointerDown(line)
    fireEvent.click(line)

    expect(screen.getByRole('dialog')).toBeTruthy()
    expect(trigger().getAttribute('aria-expanded')).toBe('true')
  })

  it('closes on a second click on the button, and opens again on a third', () => {
    renderHeader()
    fireEvent.click(trigger())

    fireEvent.pointerDown(trigger())
    fireEvent.click(trigger())
    expect(screen.queryByRole('dialog')).toBeNull()

    fireEvent.click(trigger())
    expect(screen.getByRole('dialog')).toBeTruthy()
  })

  it('listens to the document only while the popover is open', () => {
    const add = vi.spyOn(document, 'addEventListener')
    const remove = vi.spyOn(document, 'removeEventListener')
    renderHeader()
    const listened = () => add.mock.calls.filter(([type]) => type === 'keydown' || type === 'pointerdown')
    const released = () => remove.mock.calls.filter(([type]) => type === 'keydown' || type === 'pointerdown')
    expect(listened()).toHaveLength(0)

    fireEvent.click(trigger())
    expect(listened().map(([type]) => type).sort()).toEqual(['keydown', 'pointerdown'])
    expect(released()).toHaveLength(0)

    fireEvent.click(trigger())
    expect(released().map(([type]) => type).sort()).toEqual(['keydown', 'pointerdown'])
    vi.restoreAllMocks()
  })

  it.each(['running', 'waiting', 'stopped', 'failed', 'done', 'cancelled'] as const)(
    'offers the button on a %s Workflow',
    (status) => {
      renderHeader(status)

      expect(trigger()).toBeTruthy()
    },
  )
})
