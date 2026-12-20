// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { TriggerText } from '../bindings/TriggerText'
import type { ArmTarget } from '../lib/triggerArming'
import { fileDiff, repositoryStatus, startPoint, triggerDetail, triggerText } from '../test-data'
import { ArmTriggerDialog } from './ArmTriggerDialog'

afterEach(cleanup)

function open(
  target: ArmTarget,
  overrides: { loadText?: (path: string) => Promise<TriggerText>; error?: string | null; pending?: boolean; startPoints?: ReturnType<typeof startPoint>[]; startFrom?: string | null } = {},
) {
  const onSubmit = vi.fn()
  const onClose = vi.fn()
  const dialog = (shown: ArmTarget) => (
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
      startFrom={overrides.startFrom ?? null}
      target={shown}
      loadText={overrides.loadText ?? (() => Promise.reject(new Error('no load')))}
      error={overrides.error ?? null}
      pending={overrides.pending ?? false}
      onSubmit={onSubmit}
      onClose={onClose}
    />
  )
  const { rerender } = render(dialog(target))
  return { onSubmit, onClose, show: (shown: ArmTarget) => rerender(dialog(shown)) }
}

function ready(overrides: Partial<TriggerDetail> = {}): ArmTarget {
  return { state: 'ready', detail: triggerDetail(overrides) }
}

function armButton(): HTMLButtonElement {
  return screen.getByRole('button', { name: /^(Arm|Re-arm)$/ })
}

describe('ArmTriggerDialog', () => {
  it('shows the fixed Workflow worktree line and no directory choice for a template with a Start ref, and arms with no place', () => {
    const { onSubmit } = open(ready({ fingerprint: 'abc' }), { startFrom: 'origin/{{source}}' })

    expect(screen.getByText('origin/{{source}}')).toBeTruthy()
    expect(screen.getByText(/Workflow worktree from/)).toBeTruthy()
    expect(screen.queryByText('Working directory')).toBeNull()
    expect(screen.queryByRole('combobox')).toBeNull()

    fireEvent.click(armButton())

    expect(onSubmit).toHaveBeenCalledWith({
      fingerprint: 'abc',
      place: { startRef: true },
    })
  })

  it('is a modal that shows the per-file diff of the files the user accepts', () => {
    open(ready())

    expect(screen.getByRole('dialog', { name: 'Arm nightly' })).toBeTruthy()
    expect(screen.getByText('.encordia/triggers/nightly.yaml')).toBeTruthy()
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

  it('has no such box for a manual-only trigger', () => {
    open(ready({ kind: 'command', baseline_check: false, manual_only: true }))

    expect(screen.queryByRole('checkbox')).toBeNull()
    expect(screen.queryByText(/include current/i)).toBeNull()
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

  it('scrolls only the diff files and keeps the choices, the buttons and the title in view', () => {
    open(
      ready({
        kind: 'agent',
        baseline_check: true,
        texts: [
          triggerText(),
          triggerText({
            role: 'template',
            path: '.encordia/workflows/deps.yaml',
            diff: fileDiff({
              path: '.encordia/workflows/deps.yaml',
              status: 'modified',
              additions: 1,
              deletions: 1,
              patch: '@@ -1 +1 @@\n-name: old\n+name: new\n',
            }),
          }),
          triggerText({ role: 'skill', path: '.agents/skills/step/SKILL.md', diff: null }),
        ],
      }),
      { error: 'Refused' },
    )

    const scrolls = Array.from(document.querySelectorAll('.overflow-y-auto')).filter((element) =>
      /(^|\s)max-h-/.test(element.className),
    )
    expect(scrolls).toHaveLength(1)
    const scroll = scrolls[0]
    expect(scroll.textContent).toContain('.encordia/triggers/nightly.yaml')
    expect(scroll.textContent).toContain('.encordia/workflows/deps.yaml')

    const title = screen.getByRole('heading', { name: 'Arm nightly' })
    const footer = [
      screen.getByText('1 file unchanged.'),
      screen.getByRole('combobox', { name: 'Working directory' }),
      screen.getByRole('checkbox', { name: /include current occurrences/i }),
      screen.getByText(/teammates who arm the same trigger/i),
      armButton(),
      screen.getByRole('button', { name: 'Cancel' }),
      screen.getByRole('alert'),
    ]
    expect(scroll.contains(title)).toBe(false)
    for (const element of footer) {
      expect(scroll.contains(element)).toBe(false)
      expect(scroll.compareDocumentPosition(element) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    }
  })

  it('closes on Cancel', () => {
    const { onClose } = open(ready())

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))

    expect(onClose).toHaveBeenCalled()
  })

  it('shows each added, changed or removed skill file with its diff', () => {
    open(
      ready({
        texts: [
          triggerText(),
          triggerText({
            role: 'skill-file',
            path: '.agents/skills/grilling/a.sh',
            current: 'echo new\n',
            armed: 'echo old\n',
            diff: fileDiff({
              path: '.agents/skills/grilling/a.sh',
              status: 'modified',
              additions: 1,
              deletions: 1,
              patch: '@@ -1 +1 @@\n-echo old\n+echo new\n',
            }),
          }),
        ],
      }),
    )

    expect(screen.getByText('.agents/skills/grilling/a.sh')).toBeTruthy()
    expect(screen.getByText('+echo new', { exact: false })).toBeTruthy()
    expect(screen.getByText('-echo old', { exact: false })).toBeTruthy()
  })

  it('loads the content and diff of a skill file referred to without content', async () => {
    const path = '.agents/skills/grilling/big.md'
    const loadText = vi.fn().mockResolvedValue(
      triggerText({
        role: 'skill-file',
        path,
        current: 'big\n',
        diff: fileDiff({ path, status: 'added', additions: 1, deletions: 0, patch: '@@ -0,0 +1 @@\n+big\n' }),
      }),
    )
    open(
      ready({
        texts: [
          triggerText({
            role: 'skill-file',
            path,
            current: null,
            diff: null,
            content_omitted: true,
          }),
        ],
      }),
      { loadText },
    )

    expect(screen.getByText(path)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Load content' }))

    await waitFor(() => expect(screen.getByText('+big', { exact: false })).toBeTruthy())
    expect(loadText).toHaveBeenCalledWith(path)
    expect(screen.queryByRole('button', { name: 'Load content' })).toBeNull()
  })

  it('drops the content loaded once the detail is read again with another fingerprint', async () => {
    const path = '.agents/skills/grilling/big.md'
    const omitted = (fingerprint: string): ArmTarget =>
      ready({
        fingerprint,
        texts: [
          triggerText({ role: 'skill-file', path, current: null, diff: null, content_omitted: true }),
        ],
      })
    const loadText = vi.fn().mockResolvedValue(
      triggerText({
        role: 'skill-file',
        path,
        current: 'big\n',
        diff: fileDiff({ path, status: 'added', additions: 1, deletions: 0, patch: '@@ -0,0 +1 @@\n+big\n' }),
      }),
    )
    const { show } = open(omitted('aaaaaaaaaaaaaaaa'), { loadText })

    fireEvent.click(screen.getByRole('button', { name: 'Load content' }))
    await waitFor(() => expect(screen.getByText('+big', { exact: false })).toBeTruthy())

    show(omitted('bbbbbbbbbbbbbbbb'))

    expect(screen.getByRole('button', { name: 'Load content' })).toBeTruthy()
    expect(screen.queryByText('+big', { exact: false })).toBeNull()
  })

  it('says whether a skill file referred to without content was added, changed, removed or unchanged', () => {
    const omitted = (name: string, status: 'added' | 'modified' | 'deleted' | null) => {
      const path = `.agents/skills/grilling/${name}`
      return triggerText({
        role: 'skill-file',
        path,
        current: null,
        diff: status === null ? null : fileDiff({ path, status, additions: 3, deletions: 2, patch: '' }),
        content_omitted: true,
      })
    }
    open(
      ready({
        texts: [
          omitted('new.md', 'added'),
          omitted('edited.md', 'modified'),
          omitted('gone.md', 'deleted'),
          omitted('same.md', null),
        ],
      }),
    )

    const statusOf = (name: string) =>
      screen.getByText(`.agents/skills/grilling/${name}`).closest('li')
    expect(statusOf('new.md')?.querySelector('[title="added"]')).not.toBeNull()
    expect(statusOf('edited.md')?.querySelector('[title="modified"]')).not.toBeNull()
    expect(statusOf('edited.md')?.textContent).toContain('+3 −2')
    expect(statusOf('gone.md')?.querySelector('[title="deleted"]')).not.toBeNull()
    expect(statusOf('same.md')?.textContent).toContain('unchanged')
    expect(screen.getAllByRole('button', { name: 'Load content' })).toHaveLength(4)
  })
})
