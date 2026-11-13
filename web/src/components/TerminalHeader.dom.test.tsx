// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it } from 'vitest'
import type { TerminalRow } from '../bindings/TerminalRow'
import { cdCommand } from '../lib/cdCommand'
import { terminalRow } from '../test-data'
import { TerminalHeader } from './TerminalHeader'

const CWD = '/Users/demo/Library/Application Support/vibetrace/workflow-worktrees/1/20261104-101500-a1b2'

function renderHeader(terminal: TerminalRow) {
  return render(
    <MemoryRouter>
      <TerminalHeader terminal={terminal} close={{ pending: false, error: false, onClose: () => {} }} />
    </MemoryRouter>,
  )
}

function trigger(): HTMLElement {
  return screen.getByRole('button', { name: 'Copy cd command' })
}

afterEach(cleanup)

describe('TerminalHeader, the Directory command button', () => {
  it.each([
    ['running', terminalRow({ state: 'running', cwd: CWD })],
    ['exited', terminalRow({ state: 'exited', exit_code: 0, cwd: CWD })],
  ])('is offered on a %s Terminal', (_state, terminal) => {
    renderHeader(terminal)

    expect(trigger()).toBeTruthy()
  })

  it('sits right after the path and before the state', () => {
    renderHeader(terminalRow({ state: 'running', cwd: CWD }))

    const path = screen.getByTitle(CWD)
    const button = trigger()
    expect(path.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    const state = screen.getByText('running')
    expect(button.compareDocumentPosition(state) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('opens a popover with the quoted Directory command of the Terminal directory', () => {
    renderHeader(terminalRow({ cwd: CWD }))
    expect(screen.queryByRole('dialog')).toBeNull()

    fireEvent.click(trigger())

    const popover = screen.getByRole('dialog', { name: 'Copy cd command' })
    const line = screen.getByTitle(cdCommand(CWD))
    expect(line.textContent).toBe(
      "cd '/Users/demo/Library/Application Support/vibetrace/workflow-worktrees/1/20261104-101500-a1b2'",
    )
    expect(popover.contains(line)).toBe(true)
  })
})
