// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { ArmTarget } from '../lib/triggerArming'
import { repositoryStatus, startPoint, triggerDetail } from '../test-data'
import { ArmTriggerDialog } from './ArmTriggerDialog'

afterEach(cleanup)

function open(
  target: ArmTarget,
  overrides: { error?: string | null; pending?: boolean; startPoints?: ReturnType<typeof startPoint>[] } = {},
) {
  const onSubmit = vi.fn()
  const onClose = vi.fn()
  render(
    <ArmTriggerDialog
      name="nightly"
      root="/work/app"
      worktrees={[{ name: 'wt', path: '/work/app-wt' }]}
      worktreeReads={{
        statuses: [repositoryStatus()],
        repositoryError: null,
        startPoints: overrides.startPoints ?? [startPoint({ ref: 'origin/main' })],
        startPointsError: null,
      }}
      target={target}
      error={overrides.error ?? null}
      pending={overrides.pending ?? false}
      onSubmit={onSubmit}
      onClose={onClose}
    />,
  )
  return { onSubmit, onClose }
}

function ready(overrides: Partial<TriggerDetail> = {}): ArmTarget {
  return { state: 'ready', detail: triggerDetail(overrides) }
}

function armButton(): HTMLButtonElement {
  return screen.getByRole('button', { name: /^(Arm|Re-arm)$/ })
}

describe('ArmTriggerDialog', () => {
  it('is a modal that shows the per-file diff of the files the user accepts', () => {
    open(ready())

    expect(screen.getByRole('dialog', { name: 'Arm nightly' })).toBeTruthy()
    expect(screen.getByText('.vibetrace/triggers/nightly.yaml')).toBeTruthy()
    expect(screen.getByText('+version: 1', { exact: false })).toBeTruthy()
  })

  it('arms with the fingerprint read and a new Workflow worktree from the Default branch by default', () => {
    const { onSubmit } = open(ready({ fingerprint: 'feedfacecafebeef' }))

    fireEvent.click(armButton())

    expect(onSubmit).toHaveBeenCalledWith({
      fingerprint: 'feedfacecafebeef',
      place: { newWorktree: { from: 'origin/main' } },
    })
  })

  it('arms with the directory chosen when the user picks the project root', () => {
    const { onSubmit } = open(ready())

    fireEvent.change(screen.getByRole('combobox', { name: 'Working directory' }), {
      target: { value: '/work/app' },
    })
    fireEvent.click(armButton())

    expect(onSubmit).toHaveBeenCalledWith({
      fingerprint: '0a1b2c3d4e5f6071',
      place: { cwd: '/work/app' },
    })
  })

  it('arms from the Start point chosen', () => {
    const { onSubmit } = open(ready(), {
      startPoints: [startPoint({ ref: 'origin/main' }), startPoint({ ref: 'feat-x' })],
    })

    fireEvent.change(screen.getByRole('combobox', { name: 'Start from' }), {
      target: { value: 'feat-x' },
    })
    fireEvent.click(armButton())

    expect(onSubmit).toHaveBeenCalledWith({
      fingerprint: '0a1b2c3d4e5f6071',
      place: { newWorktree: { from: 'feat-x' } },
    })
  })

  it('lists the errors of an invalid file and cannot arm it', () => {
    const { onSubmit } = open(
      ready({ state: 'invalid', errors: [{ line: 2, message: 'unknown template `nope`' }] }),
    )

    expect(screen.getByText('unknown template `nope`')).toBeTruthy()
    expect(armButton().disabled).toBe(true)
    fireEvent.click(armButton())
    expect(onSubmit).not.toHaveBeenCalled()
  })

  it('cannot arm while the request is on its way', () => {
    open(ready(), { pending: true })

    expect(armButton().disabled).toBe(true)
  })

  it('offers "include current occurrences" for a trigger with a Baseline check, off by default', () => {
    const { onSubmit } = open(ready({ kind: 'command', baseline_check: true }))

    const box = screen.getByRole('checkbox', { name: /include current occurrences/i })
    expect((box as HTMLInputElement).checked).toBe(false)
    fireEvent.click(armButton())

    expect(onSubmit).toHaveBeenCalledWith({
      fingerprint: '0a1b2c3d4e5f6071',
      place: { newWorktree: { from: 'origin/main' } },
      includeCurrent: false,
    })
  })

  it('arms with the current occurrences included when the box is ticked', () => {
    const { onSubmit } = open(ready({ kind: 'command', baseline_check: true }))

    fireEvent.click(screen.getByRole('checkbox', { name: /include current occurrences/i }))
    fireEvent.click(armButton())

    expect(onSubmit).toHaveBeenCalledWith({
      fingerprint: '0a1b2c3d4e5f6071',
      place: { newWorktree: { from: 'origin/main' } },
      includeCurrent: true,
    })
  })

  it('says next to the box that the Baseline check of an agent is a paid session', () => {
    open(ready({ kind: 'agent', baseline_check: true }))

    const box = screen.getByRole('checkbox', { name: /include current occurrences/i })
    expect(box.closest('label')?.textContent).toMatch(/paid session/i)
  })

  it('does not call the Baseline check of a command a paid session', () => {
    open(ready({ kind: 'command', baseline_check: true }))

    expect(screen.queryByText(/paid session/i)).toBeNull()
  })

  it('has no such box for a trigger without a Baseline check', () => {
    open(ready({ kind: 'command', baseline_check: false }))

    expect(screen.queryByRole('checkbox')).toBeNull()
  })

  it('can arm a valid file', () => {
    open(ready())

    expect(armButton().disabled).toBe(false)
  })

  it('says Re-arm for a trigger already armed', () => {
    open(ready({ state: 'needs_review' }))

    expect(screen.getByRole('dialog', { name: 'Re-arm nightly' })).toBeTruthy()
    expect(armButton().textContent).toBe('Re-arm')
  })

  it('warns that teammates who arm the same trigger launch their own Workflows', () => {
    open(ready())

    expect(screen.getByText(/teammates who arm the same trigger launch their own Workflows/i)).toBeTruthy()
  })

  it("shows the refusal of the arm request, such as the stale-files message", () => {
    open(ready(), { error: 'The files changed since you opened this dialog' })

    expect(screen.getByRole('alert').textContent).toContain('The files changed since you opened')
  })

  it('waits for the detail, and cannot arm what it could not read', () => {
    cleanup()
    open({ state: 'loading' })
    expect(screen.getByText('Loading the trigger…')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Arm' })).toBeNull()

    cleanup()
    open({ state: 'unavailable', message: 'This trigger is no longer in the project.' })
    expect(screen.getByRole('alert').textContent).toBe('This trigger is no longer in the project.')
    expect(screen.queryByRole('button', { name: 'Arm' })).toBeNull()
  })

  it('closes on Cancel', () => {
    const { onClose } = open(ready())

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))

    expect(onClose).toHaveBeenCalled()
  })
})
