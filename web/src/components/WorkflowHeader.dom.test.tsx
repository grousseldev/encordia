// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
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

  it('caps its width at the room left between the button and the right edge of the window', () => {
    renderHeader()
    vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(1280)
    vi.spyOn(trigger(), 'getBoundingClientRect').mockReturnValue(new DOMRect(900, 40, 18, 18))

    fireEvent.click(trigger())

    expect(screen.getByRole('dialog').style.maxWidth).toBe('min(32rem, 372px)')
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

const FAILURE = 'Copy failed: select the command and copy it'

function openPopover() {
  renderHeader()
  fireEvent.click(trigger())
}

async function clickCopy() {
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: /^Copy$|^Copied$/ }))
  })
}

describe('WorkflowHeader, copying the Directory command', () => {
  const clipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

  function stubClipboard(writeText: (text: string) => Promise<void>) {
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
  }

  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
    if (clipboard) Object.defineProperty(navigator, 'clipboard', clipboard)
    else Reflect.deleteProperty(navigator, 'clipboard')
  })

  it('puts exactly the displayed command in the clipboard, once', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    stubClipboard(writeText)
    openPopover()

    await clickCopy()

    expect(writeText).toHaveBeenCalledTimes(1)
    expect(writeText).toHaveBeenCalledWith(cdCommand(CWD))
    expect(writeText.mock.calls[0][0]).not.toMatch(/\n$/)
  })

  it('says Copied for 2 s then Copy again, with the popover still open', async () => {
    stubClipboard(vi.fn().mockResolvedValue(undefined))
    openPopover()
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()

    await clickCopy()

    expect(screen.getByRole('button', { name: 'Copied' })).toBeTruthy()
    expect(screen.getByRole('dialog')).toBeTruthy()
    expect(screen.queryByRole('alert')).toBeNull()

    act(() => {
      vi.advanceTimersByTime(1999)
    })
    expect(screen.getByRole('button', { name: 'Copied' })).toBeTruthy()
    act(() => {
      vi.advanceTimersByTime(1)
    })
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull()
    expect(screen.getByRole('dialog')).toBeTruthy()
  })

  it('restarts the 2 s on a new copy', async () => {
    stubClipboard(vi.fn().mockResolvedValue(undefined))
    openPopover()
    await clickCopy()
    act(() => {
      vi.advanceTimersByTime(1500)
    })

    await clickCopy()
    act(() => {
      vi.advanceTimersByTime(1500)
    })

    expect(screen.getByRole('button', { name: 'Copied' })).toBeTruthy()
    act(() => {
      vi.advanceTimersByTime(500)
    })
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()
  })

  it('shows the failure message and never Copied when writeText rejects', async () => {
    stubClipboard(vi.fn().mockRejectedValue(new Error('denied')))
    openPopover()

    await clickCopy()

    expect(screen.getByRole('alert').textContent).toBe(FAILURE)
    expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull()
    expect(screen.getByTitle(cdCommand(CWD))).toBeTruthy()
  })

  it('shows the failure message without navigator.clipboard, and nothing throws', async () => {
    Reflect.deleteProperty(navigator, 'clipboard')
    openPopover()

    await clickCopy()

    expect(screen.getByRole('alert').textContent).toBe(FAILURE)
    expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull()
  })

  it('shows the failure message when writeText is missing', async () => {
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {} })
    openPopover()

    await clickCopy()

    expect(screen.getByRole('alert').textContent).toBe(FAILURE)
  })

  it('clears the failure message on the next attempt', async () => {
    const writeText = vi.fn().mockRejectedValueOnce(new Error('denied')).mockResolvedValue(undefined)
    stubClipboard(writeText)
    openPopover()
    await clickCopy()
    expect(screen.getByRole('alert')).toBeTruthy()

    await clickCopy()

    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.getByRole('button', { name: 'Copied' })).toBeTruthy()
  })

  it('starts again from Copy when the popover is reopened', async () => {
    stubClipboard(vi.fn().mockResolvedValue(undefined))
    openPopover()
    await clickCopy()
    fireEvent.click(trigger())
    fireEvent.click(trigger())

    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull()
  })

  it('starts again without the failure message when the popover is reopened', async () => {
    stubClipboard(vi.fn().mockRejectedValue(new Error('denied')))
    openPopover()
    await clickCopy()
    fireEvent.keyDown(document, { key: 'Escape' })
    fireEvent.click(trigger())

    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()
  })

  it('cancels the timer when the popover closes', async () => {
    stubClipboard(vi.fn().mockResolvedValue(undefined))
    openPopover()
    await clickCopy()
    fireEvent.click(trigger())

    expect(vi.getTimerCount()).toBe(0)
  })

  it('cancels the timer when it unmounts', async () => {
    stubClipboard(vi.fn().mockResolvedValue(undefined))
    const { unmount } = renderHeader()
    fireEvent.click(trigger())
    await clickCopy()

    unmount()

    expect(vi.getTimerCount()).toBe(0)
  })
})
