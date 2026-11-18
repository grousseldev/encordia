// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it } from 'vitest'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import type { TerminalRow } from '../bindings/TerminalRow'
import { cdCommand } from '../lib/cdCommand'
import { vscodeUrl } from '../lib/vscodeUrl'
import { terminalRow } from '../test-data'
import { TerminalHeader } from './TerminalHeader'

const CWD = '/Users/demo/Library/Application Support/encordia/workflow-worktrees/1/20261104-101500-a1b2'
const ITEM_CWD = '/Users/demo/Library/Application Support/encordia/worktrees/7/t42'
const ITEM_LINK: SessionWorkflow = { id: 7, name: 'Release run', step_id: 'implement', item_id: 't42' }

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
    ['a running launched session', terminalRow({ state: 'running', cwd: CWD })],
    ['an exited launched session', terminalRow({ state: 'exited', exit_code: 0, cwd: CWD })],
    ['a running Step', terminalRow({ state: 'running', cwd: ITEM_CWD, workflow: ITEM_LINK })],
    [
      'an exited Step',
      terminalRow({ state: 'exited', exit_code: 0, cwd: ITEM_CWD, workflow: ITEM_LINK }),
    ],
  ])('is offered on %s Terminal', (_kind, terminal) => {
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
      "cd '/Users/demo/Library/Application Support/encordia/workflow-worktrees/1/20261104-101500-a1b2'",
    )
    expect(popover.contains(line)).toBe(true)
  })

  it("targets the Item worktree on the Step terminal of a parallel step's item", () => {
    renderHeader(terminalRow({ cwd: ITEM_CWD, workflow: ITEM_LINK }))

    fireEvent.click(trigger())

    const popover = screen.getByRole('dialog', { name: 'Copy cd command' })
    expect(popover.contains(screen.getByTitle(cdCommand(ITEM_CWD)))).toBe(true)
  })
})

describe('TerminalHeader, the Open in VS Code link', () => {
  it('is an icon next to the button, outside the popover, for the Terminal directory', () => {
    renderHeader(terminalRow({ cwd: CWD }))

    const link = screen.getByRole('link', { name: 'Open in VS Code' })

    expect(link.getAttribute('href')).toBe(vscodeUrl(CWD))
    expect(link.getAttribute('title')).toBe('Open in VS Code')
    expect(link.querySelector('svg')?.getAttribute('aria-hidden')).toBe('true')
    expect(screen.queryByRole('dialog')).toBeNull()
  })
})
