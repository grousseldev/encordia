// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { TriggerPause } from '../bindings/TriggerPause'
import { triggerPause, triggerRow } from '../test-data'
import { ProjectTriggers } from './ProjectTriggers'

afterEach(cleanup)

function open(
  state: TriggerPause | null,
  overrides: { error?: string | null; busy?: boolean; noTriggers?: boolean } = {},
) {
  const onSet = vi.fn()
  render(
    <MemoryRouter>
    <ProjectTriggers
      projectId={12}
      triggers={overrides.noTriggers ? [] : [triggerRow({ state: 'armed' })]}
      error={null}
      actionError={null}
      busy={false}
      pause={{ state, error: overrides.error ?? null, busy: overrides.busy ?? false, onSet }}
      onArm={() => {}}
      onDisarm={() => {}}
    />
    </MemoryRouter>,
  )
  return onSet
}

function pauseSwitch(): HTMLInputElement {
  return screen.getByRole('switch', { name: 'Pause all triggers' }) as HTMLInputElement
}

describe('a trigger of the Triggers section', () => {
  it("links its name to the trigger's page", () => {
    open(triggerPause())

    expect(screen.getByRole('link', { name: 'nightly' }).getAttribute('href')).toBe(
      '/projects/12/triggers/nightly',
    )
  })
})

describe('the Pause switch of the Triggers section', () => {
  it('is off while the triggers run, and turning it on asks for the pause', () => {
    const onSet = open(triggerPause())

    expect(pauseSwitch().checked).toBe(false)
    fireEvent.click(pauseSwitch())

    expect(onSet).toHaveBeenCalledExactlyOnceWith(true)
  })

  it('is on while paused, says since when, and turning it off lifts the pause', () => {
    const since = '2026-01-01T10:00:00Z'
    const onSet = open(triggerPause({ paused: true, since }))

    expect(pauseSwitch().checked).toBe(true)
    expect(screen.getByText(new Date(since).toLocaleString(), { exact: false })).toBeTruthy()
    fireEvent.click(pauseSwitch())

    expect(onSet).toHaveBeenCalledExactlyOnceWith(false)
  })

  it('is there when the project has no trigger, since the pause is global', () => {
    open(triggerPause(), { noTriggers: true })

    expect(pauseSwitch()).toBeTruthy()
  })

  it('cannot be flipped before the pause is known or while a change is on its way', () => {
    open(null)
    expect(pauseSwitch().disabled).toBe(true)
    cleanup()

    open(triggerPause(), { busy: true })
    expect(pauseSwitch().disabled).toBe(true)
  })

  it('shows why the last change failed', () => {
    open(triggerPause(), { error: 'Could not change the pause. Try again.' })

    expect(screen.getByRole('alert').textContent).toBe('Could not change the pause. Try again.')
  })
})
