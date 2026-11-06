import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TriggerRow } from '../bindings/TriggerRow'
import { triggerPause, triggerRow } from '../test-data'
import { ProjectTriggers } from './ProjectTriggers'

function render(triggers: TriggerRow[] | null, error: string | null = null) {
  return renderToStaticMarkup(
    <MemoryRouter>
    <ProjectTriggers
      projectId={12}
      triggers={triggers}
      error={error}
      actionError={null}
      busy={false}
      pause={{ state: triggerPause(), error: null, busy: false, onSet: () => {} }}
      onArm={() => {}}
      onDisarm={() => {}}
    />
    </MemoryRouter>,
  )
}

describe('ProjectTriggers', () => {
  it('lists each trigger with its name, kind, target template and state badge', () => {
    const markup = render([
      triggerRow({ name: 'nightly', kind: 'cron', template: 'deps', state: 'armed' }),
      triggerRow({ name: 'chain', kind: 'workflow_end', template: 'feature-impl', state: 'unarmed' }),
    ])

    expect(markup).toContain('>nightly<')
    expect(markup).toContain('>cron<')
    expect(markup).toContain('>deps<')
    expect(markup).toContain('>armed<')
    expect(markup).toContain('>chain<')
    expect(markup).toContain('>workflow end<')
    expect(markup).toContain('>feature-impl<')
    expect(markup).toContain('>not armed<')
  })

  it('offers Arm on an unarmed trigger, Re-arm and Disarm on an armed one', () => {
    const unarmed = render([triggerRow({ state: 'unarmed' })])
    const armed = render([triggerRow({ state: 'armed' })])

    expect(unarmed).toContain('>Arm<')
    expect(unarmed).not.toContain('>Disarm<')
    expect(armed).toContain('>Re-arm<')
    expect(armed).toContain('>Disarm<')
    expect(armed).not.toContain('>Arm<')
  })

  it('offers Re-arm on a trigger that needs review', () => {
    expect(render([triggerRow({ state: 'needs_review' })])).toContain('>Re-arm<')
  })

  it('lists the errors of an invalid trigger and offers no way to arm it', () => {
    const markup = render([
      triggerRow({
        state: 'invalid',
        errors: [{ line: 4, message: 'unknown template `nope`' }],
      }),
    ])

    expect(markup).toContain('>invalid<')
    expect(markup).toContain('line 4')
    expect(markup).toContain('unknown template `nope`')
    expect(markup).not.toContain('>Arm<')
    expect(markup).not.toContain('>Re-arm<')
  })

  it('offers nothing on a removed trigger', () => {
    const markup = render([triggerRow({ state: 'removed' })])

    expect(markup).toContain('>removed<')
    expect(markup).not.toContain('<button')
  })

  it('shows the latest check failure when there is one', () => {
    const markup = render([
      triggerRow({
        state: 'armed',
        latest_failure: { at: '2026-01-01T10:00:00Z', reason: 'gh: not logged in' },
      }),
    ])

    expect(markup).toContain('gh: not logged in')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
  })

  it('says it is loading, and says where trigger files go when there are none', () => {
    expect(render(null)).toContain('Loading triggers')
    expect(render([])).toContain('.vibetrace/triggers/')
  })

  it('shows why the list could not be read', () => {
    expect(render(null, 'Could not read the triggers: 500')).toContain(
      'Could not read the triggers: 500',
    )
  })

  it('disables the buttons while a request is on its way', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <ProjectTriggers
          projectId={12}
          triggers={[triggerRow({ state: 'armed' })]}
          error={null}
          actionError={null}
          busy={true}
          pause={{ state: triggerPause(), error: null, busy: false, onSet: () => {} }}
          onArm={() => {}}
          onDisarm={() => {}}
        />
      </MemoryRouter>,
    )

    expect(markup.match(/<button[^>]*disabled=""/g)).toHaveLength(2)
  })
})
