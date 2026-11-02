import type { ReactElement, ReactNode } from 'react'
import { isValidElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it, vi } from 'vitest'
import { SubscriptionsControl } from './SubscriptionsControl'

function elements(node: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(node)) return node.flatMap(elements)
  if (!isValidElement<Record<string, unknown>>(node)) return []
  return [node, ...elements(node.props.children as ReactNode)]
}

describe('SubscriptionsControl', () => {
  it('is a Subscriptions button that opens a dialog, and shows no dialog while closed', () => {
    const onOpen = vi.fn()
    const tree = SubscriptionsControl({ open: false, onOpen, onClose: () => {} })

    const button = elements(tree).find((el) => el.type === 'button')
    if (button === undefined) throw new Error('no button')
    expect(button.props.children).toBe('Subscriptions')
    expect(button.props['aria-haspopup']).toBe('dialog')
    ;(button.props.onClick as () => void)()
    expect(onOpen).toHaveBeenCalledTimes(1)
    expect(elements(tree).some((el) => typeof el.type === 'function')).toBe(false)
  })

  it('shows the Subscriptions dialog once open, and closing it is the caller\'s onClose', () => {
    const onClose = vi.fn()
    const tree = SubscriptionsControl({ open: true, onOpen: () => {}, onClose })

    const dialog = elements(tree).find((el) => 'onClose' in el.props)
    if (dialog === undefined) throw new Error('no dialog')
    ;(dialog.props.onClose as () => void)()
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it('renders only the button while closed', () => {
    const markup = renderToStaticMarkup(
      SubscriptionsControl({ open: false, onOpen: () => {}, onClose: () => {} }),
    )

    expect(markup).toMatch(/^<button[^>]*>Subscriptions<\/button>$/)
  })
})
