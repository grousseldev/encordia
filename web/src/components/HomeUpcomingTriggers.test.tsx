import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TriggerPause } from '../bindings/TriggerPause'
import type { UpcomingTrigger } from '../lib/upcomingTriggers'
import { TRIGGER_NOW, localInstant, triggerPause, triggerRow } from '../test-data'
import { HomeUpcomingTriggers } from './HomeUpcomingTriggers'

function render(
  rows: UpcomingTrigger[],
  pause: TriggerPause | null = triggerPause(),
  failedProjects = 0,
  pauseFailed = false,
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <HomeUpcomingTriggers
        rows={rows}
        pause={pause}
        pauseFailed={pauseFailed}
        failedProjects={failedProjects}
        now={new Date(TRIGGER_NOW)}
      />
    </MemoryRouter>,
  )
}

function time(day: number, hour: number, minute: number): string {
  return new Date(2026, 0, day, hour, minute).toLocaleTimeString([], {
    hour: 'numeric',
    minute: '2-digit',
  })
}

describe('HomeUpcomingTriggers', () => {
  it('shows a row with its name, project, kind, template and Next due time', () => {
    const markup = render([
      {
        project: { id: 12, name: 'my-app' },
        trigger: triggerRow({
          name: 'nightly',
          kind: 'cron',
          template: 'deps',
          state: 'armed',
          next_due: { at: localInstant(2, 15, 32) },
        }),
      },
    ])

    expect(markup).toMatch(/<h2[^>]*>Upcoming triggers<\/h2>/)
    expect(markup).toContain('my-app')
    expect(markup).toContain('cron')
    expect(markup).toContain('deps')
    expect(markup).toContain(`Next ${time(2, 15, 32)}`)
  })

  it('links the name to the Trigger page', () => {
    const markup = render([
      {
        project: { id: 12, name: 'my-app' },
        trigger: triggerRow({ name: 'nightly', state: 'armed', next_due: 'at_once' }),
      },
    ])

    expect(markup).toMatch(/<a [^>]*href="\/projects\/12\/triggers\/nightly"[^>]*>nightly<\/a>/)
  })

  it('puts the relative time in the title of a timed Next due line', () => {
    const markup = render([
      {
        project: { id: 12, name: 'my-app' },
        trigger: triggerRow({ state: 'armed', next_due: { at: localInstant(2, 15, 32) } }),
      },
    ])

    expect(markup).toMatch(/title="in 3 h"[^>]*>Next /)
  })

  it('says at once and after the current check, without a title', () => {
    const markup = render([
      {
        project: { id: 12, name: 'my-app' },
        trigger: triggerRow({ name: 'a', state: 'armed', next_due: 'at_once' }),
      },
      {
        project: { id: 12, name: 'my-app' },
        trigger: triggerRow({ name: 'b', state: 'armed', next_due: 'after_current_check' }),
      },
    ])

    expect(markup).toContain('Next at once')
    expect(markup).toContain('Next after the current check')
    expect(markup).not.toContain('title=')
  })

  it('keeps the rows in the order given and offers no action', () => {
    const markup = render([
      {
        project: { id: 1, name: 'one' },
        trigger: triggerRow({ name: 'first-one', state: 'armed', next_due: 'at_once' }),
      },
      {
        project: { id: 2, name: 'two' },
        trigger: triggerRow({ name: 'second-one', state: 'armed', next_due: 'at_once' }),
      },
    ])

    expect(markup.indexOf('first-one')).toBeLessThan(markup.indexOf('second-one'))
    expect(markup).not.toMatch(/<button(?![^>]*aria-controls)/)
    expect(markup).not.toContain('No upcoming trigger.')
  })

  it('groups the rows by project under one heading linking to the project, with its count', () => {
    const t = (name: string) => triggerRow({ name, state: 'armed', next_due: 'at_once' })
    const markup = render([
      { project: { id: 1, name: 'one' }, trigger: t('a') },
      { project: { id: 2, name: 'two' }, trigger: t('b') },
      { project: { id: 1, name: 'one' }, trigger: t('c') },
    ])

    expect(markup.match(/href="\/projects\/1"/g)).toHaveLength(1)
    expect(markup).toMatch(/href="\/projects\/2"[^>]*>two/)
    expect(markup).toMatch(/href="\/projects\/1"[^>]*>one<\/a><span[^>]*><span[^>]*> \(<\/span>2<span[^>]*>\)<\/span><\/span>/)
    expect(markup).toMatch(/href="\/projects\/2"[^>]*>two<\/a><span[^>]*><span[^>]*> \(<\/span>1<span[^>]*>\)<\/span><\/span>/)
    expect(markup.indexOf('/triggers/a')).toBeLessThan(markup.indexOf('/triggers/c'))
    expect(markup.indexOf('/triggers/c')).toBeLessThan(markup.indexOf('/triggers/b'))
  })

  it('still shows the project subtitle once when there is a single project', () => {
    const t = (name: string) => triggerRow({ name, state: 'armed', next_due: 'at_once' })
    const markup = render([
      { project: { id: 1, name: 'one' }, trigger: t('a') },
      { project: { id: 1, name: 'one' }, trigger: t('b') },
    ])

    expect(markup.match(/href="\/projects\/1"/g)).toHaveLength(1)
    expect(markup).toMatch(/href="\/projects\/1"[^>]*>one/)
  })

  it('folds the groups at first, the rows being there under a hidden container', () => {
    const markup = render([
      { project: { id: 1, name: 'one' }, trigger: triggerRow({ name: 'a', state: 'armed', next_due: 'at_once' }) },
    ])

    expect(markup).toMatch(/aria-expanded="false"/)
    expect(markup).toMatch(/<div id="[^"]*" hidden="">\s*<ul[^>]*>.*\/triggers\/a/)
  })

  it('says there is no upcoming trigger when the list is empty', () => {
    const markup = render([])

    expect(markup).toMatch(/<h2[^>]*>Upcoming triggers<\/h2>/)
    expect(markup).toContain('No upcoming trigger.')
    expect(markup).not.toContain('paused')
  })

  it('says the Triggers are paused, with since when, instead of the empty line', () => {
    const markup = render([], triggerPause({ paused: true, since: localInstant(2, 9, 0) }))

    expect(markup).toContain('Triggers paused since ')
    expect(markup).not.toContain('Triggers paused since ?')
    expect(markup).not.toContain('No upcoming trigger.')
  })

  it('shows the empty line while the pause is not read yet', () => {
    expect(render([], null)).toContain('No upcoming trigger.')
  })

  it('tells in red that the pause could not be read, instead of the empty line', () => {
    const markup = render([], null, 0, true)

    expect(markup).toMatch(/class="[^"]*text-error[^"]*"[^>]*>Could not read the Trigger pause\.</)
    expect(markup).not.toContain('No upcoming trigger.')
  })

  it('tells in red how many projects could not be read, besides the Triggers read', () => {
    const markup = render(
      [
        {
          project: { id: 1, name: 'one' },
          trigger: triggerRow({ name: 'nightly', state: 'armed', next_due: 'at_once' }),
        },
      ],
      triggerPause(),
      2,
    )

    expect(markup).toContain('nightly')
    expect(markup).toMatch(
      /class="[^"]*text-error[^"]*"[^>]*>Could not read the triggers of 2 projects\.</,
    )
  })

  it('writes project in the singular for one failed read, and says nothing when none failed', () => {
    expect(render([], triggerPause(), 1)).toContain('Could not read the triggers of 1 project.')
    expect(render([])).not.toContain('Could not read')
  })
})
