import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { startPoint } from '../test-data'
import { StartFromSelect } from './StartFromSelect'

function render(value: string) {
  return renderToStaticMarkup(
    <StartFromSelect
      startPoints={[
        startPoint({ ref: 'origin/main', commit: '1a2b3c4d5e6f'.padEnd(40, '0') }),
        startPoint({ ref: 'feat-x', commit: 'f'.repeat(40) }),
        startPoint({ ref: 'feat-y', clean: false, reason: '2 behind origin/feat-y' }),
      ]}
      value={value}
      onChange={() => {}}
      className="field"
    />,
  )
}

describe('StartFromSelect', () => {
  it('lists the start points in the order given, each with its short commit', () => {
    const markup = render('origin/main')

    expect(markup).toContain('Start from')
    expect(markup).toContain('origin/main (1a2b3c4)')
    expect(markup).toContain('feat-x (fffffff)')
    expect(markup.indexOf('origin/main (')).toBeLessThan(markup.indexOf('feat-x ('))
  })

  it('disables a start point that is not clean and labels it with its reason', () => {
    const markup = render('origin/main')

    expect(markup).toMatch(/<option[^>]*value="feat-y"[^>]*disabled/)
    expect(markup).toContain('feat-y (2 behind origin/feat-y)')
    expect(markup).not.toMatch(/<option[^>]*value="origin\/main"[^>]*disabled/)
    expect(markup).not.toMatch(/<option[^>]*value="feat-x"[^>]*disabled/)
  })

  it('selects the given start point', () => {
    expect(render('feat-x')).toMatch(/<option[^>]*value="feat-x"[^>]*selected/)
  })
})
