// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, describe, expect, it } from 'vitest'
import { MultiSelect } from './MultiSelect'

function Harness({ initial = [] }: { initial?: string[] }) {
  const [selected, setSelected] = useState(initial)
  return (
    <div>
      <p data-testid="outside">outside</p>
      <MultiSelect label="Areas" options={['api', 'core', 'web']} selected={selected} onChange={setSelected} />
      <p data-testid="value">{selected.join(',')}</p>
    </div>
  )
}

const trigger = () => screen.getByRole('button', { name: /^Areas/ })

afterEach(cleanup)

describe('MultiSelect', () => {
  it('is closed at first, and its button opens a popover with one checkbox per option', () => {
    render(<Harness />)
    expect(trigger().getAttribute('aria-expanded')).toBe('false')
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0)

    fireEvent.click(trigger())

    expect(trigger().getAttribute('aria-haspopup')).toBe('true')
    expect(trigger().getAttribute('aria-expanded')).toBe('true')
    expect(screen.getAllByRole('checkbox').map((box) => box.parentElement?.textContent)).toEqual([
      'api',
      'core',
      'web',
    ])
  })

  it('toggles the options and counts them on the button', () => {
    render(<Harness />)
    fireEvent.click(trigger())

    fireEvent.click(screen.getByRole('checkbox', { name: 'web' }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'api' }))

    expect(screen.getByTestId('value').textContent).toBe('web,api')
    expect(trigger().textContent).toBe('Areas (2)')
    expect((screen.getByRole('checkbox', { name: 'web' }) as HTMLInputElement).checked).toBe(true)

    fireEvent.click(screen.getByRole('checkbox', { name: 'web' }))

    expect(screen.getByTestId('value').textContent).toBe('api')
    expect(trigger().textContent).toBe('Areas (1)')
  })

  it('closes on Escape and gives the focus back to the button', () => {
    render(<Harness />)
    fireEvent.click(trigger())

    fireEvent.keyDown(document, { key: 'Escape' })

    expect(screen.queryAllByRole('checkbox')).toHaveLength(0)
    expect(document.activeElement).toBe(trigger())
  })

  it('closes on a pointerdown outside, and stays open on one inside', () => {
    render(<Harness />)
    fireEvent.click(trigger())

    fireEvent.pointerDown(screen.getByRole('checkbox', { name: 'core' }))
    expect(screen.getAllByRole('checkbox')).toHaveLength(3)

    fireEvent.pointerDown(screen.getByTestId('outside'))
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0)
  })

  it('shows what is already selected', () => {
    render(<Harness initial={['core']} />)

    expect(trigger().textContent).toBe('Areas (1)')
  })
})
