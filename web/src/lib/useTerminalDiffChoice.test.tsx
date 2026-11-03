import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { heldChoice, useTerminalDiffChoice } from './useTerminalDiffChoice'

function shown(terminalId: string): string {
  function Probe() {
    const [choice] = useTerminalDiffChoice(terminalId)
    return <p>{choice}</p>
  }
  return renderToStaticMarkup(<Probe />)
}

describe('useTerminalDiffChoice', () => {
  it('starts on Step', () => {
    expect(shown('t1')).toBe('<p>step</p>')
  })
})

describe('heldChoice, the choice kept for a Terminal', () => {
  it('is Step when nothing was chosen', () => {
    expect(heldChoice(null, 't1')).toBe('step')
  })

  it("is the Terminal's choice, whatever the current session does", () => {
    expect(heldChoice({ terminalId: 't1', choice: 'head' }, 't1')).toBe('head')
    expect(heldChoice({ terminalId: 't1', choice: 'branch' }, 't1')).toBe('branch')
  })

  it('is Step again on another Terminal, even if the component stays mounted', () => {
    expect(heldChoice({ terminalId: 't1', choice: 'head' }, 't2')).toBe('step')
  })
})
