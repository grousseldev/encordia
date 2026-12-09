// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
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

  describe('placement', () => {
    const realInnerHeight = window.innerHeight
    const realScrollHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollHeight')

    function mockLayout(rect: { top: number; bottom: number; left: number; width: number }, innerHeight: number) {
      vi.spyOn(HTMLButtonElement.prototype, 'getBoundingClientRect').mockReturnValue({
        ...rect,
        right: rect.left + rect.width,
        height: rect.bottom - rect.top,
        x: rect.left,
        y: rect.top,
        toJSON: () => ({}),
      })
      Object.defineProperty(window, 'innerHeight', { configurable: true, value: innerHeight })
      Object.defineProperty(HTMLElement.prototype, 'scrollHeight', { configurable: true, value: 100 })
    }

    afterEach(() => {
      vi.restoreAllMocks()
      Object.defineProperty(window, 'innerHeight', { configurable: true, value: realInnerHeight })
      if (realScrollHeight) Object.defineProperty(HTMLElement.prototype, 'scrollHeight', realScrollHeight)
      else Reflect.deleteProperty(HTMLElement.prototype, 'scrollHeight')
    })

    it('is fixed right below the button, capped to the room left', () => {
      mockLayout({ top: 100, bottom: 130, left: 50, width: 80 }, 600)
      render(<Harness />)
      fireEvent.click(trigger())

      const popover = screen.getByRole('group', { name: 'Areas' })
      expect(popover.style.position).toBe('fixed')
      expect(popover.style.left).toBe('50px')
      expect(popover.style.top).toBe('134px')
      expect(popover.style.bottom).toBe('')
      expect(popover.style.maxHeight).toBe('240px')
      expect(popover.style.minWidth).toBe('160px')
    })

    it('opens above the button near the bottom of the window', () => {
      mockLayout({ top: 560, bottom: 590, left: 50, width: 80 }, 600)
      render(<Harness />)
      fireEvent.click(trigger())

      const popover = screen.getByRole('group', { name: 'Areas' })
      expect(popover.style.position).toBe('fixed')
      expect(popover.style.top).toBe('')
      expect(popover.style.bottom).toBe('44px')
      expect(popover.style.maxHeight).toBe('240px')
    })

    it('caps the height to the room when neither side fits', () => {
      mockLayout({ top: 40, bottom: 130, left: 50, width: 80 }, 200)
      render(<Harness />)
      fireEvent.click(trigger())

      const popover = screen.getByRole('group', { name: 'Areas' })
      expect(popover.style.top).toBe('134px')
      expect(popover.style.maxHeight).toBe('58px')
    })

    it('follows the button on resize and on scroll, only while open', () => {
      mockLayout({ top: 100, bottom: 130, left: 50, width: 80 }, 600)
      render(<Harness />)
      fireEvent.click(trigger())
      const popover = screen.getByRole('group', { name: 'Areas' })

      vi.spyOn(HTMLButtonElement.prototype, 'getBoundingClientRect').mockReturnValue({
        top: 70, bottom: 100, left: 20, right: 100, width: 80, height: 30, x: 20, y: 70, toJSON: () => ({}),
      })
      fireEvent.scroll(document.body)
      expect(popover.style.top).toBe('104px')
      expect(popover.style.left).toBe('20px')

      fireEvent.keyDown(document, { key: 'Escape' })
      const spy = vi.spyOn(HTMLButtonElement.prototype, 'getBoundingClientRect')
      spy.mockClear()
      fireEvent(window, new Event('resize'))
      expect(spy).not.toHaveBeenCalled()
    })
  })

  it('shows what is already selected', () => {
    render(<Harness initial={['core']} />)

    expect(trigger().textContent).toBe('Areas (1)')
  })
})
