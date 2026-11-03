import type { ReactElement, ReactNode } from 'react'
import { isValidElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it, vi } from 'vitest'
import { subscriptionLimit, subscriptionRow } from '../test-data'
import {
  SubscriptionRowView,
  SubscriptionsDialogView,
  type SubscriptionsDialogViewProps,
} from './SubscriptionsDialog'

const NOW = new Date(2026, 9, 30, 10, 0)

function local(hour: number, minute: number): string {
  return new Date(2026, 9, 30, hour, minute).toISOString()
}

/** Every element of a rendered tree (not expanding function components). */
function elements(node: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(node)) return node.flatMap(elements)
  if (!isValidElement<Record<string, unknown>>(node)) return []
  return [node, ...elements(node.props.children as ReactNode)]
}

function dialogProps(
  overrides: Partial<SubscriptionsDialogViewProps> = {},
): SubscriptionsDialogViewProps {
  return {
    rows: [subscriptionRow()],
    error: null,
    now: NOW,
    confirming: null,
    pendingSource: null,
    requestError: null,
    onTrack: () => {},
    onConfirm: () => {},
    onCancel: () => {},
    onClose: () => {},
    ...overrides,
  }
}

function render(props: Partial<SubscriptionsDialogViewProps> = {}) {
  return renderToStaticMarkup(<SubscriptionsDialogView {...dialogProps(props)} />)
}

/** The Subscriptions dialog's `<li>` of the Source named `label`. */
function section(markup: string, label: string): string {
  const match = markup.match(new RegExp(`<li[^>]*>(?:(?!</li>).)*${label}(?:(?!</li>).)*</li>`))
  if (match === null) throw new Error(`no row "${label}" in ${markup}`)
  return match[0]
}

/** The prop `name` of the first element of `tree` that has it, as a function. */
function handler(tree: ReactNode, name: string): (...args: unknown[]) => void {
  const found = elements(tree).find((el) => name in el.props)
  if (found === undefined) throw new Error(`no element with ${name}`)
  return found.props[name] as (...args: unknown[]) => void
}

describe('SubscriptionsDialogView', () => {
  it('is a modal dialog titled Subscriptions', () => {
    const markup = render()

    expect(markup).toContain('role="dialog"')
    expect(markup).toMatch(/<h2[^>]*>Subscriptions<\/h2>/)
  })

  it("shows a row per Source with its name, account, channel, 'as of' time and gauges", () => {
    const markup = render({
      rows: [
        subscriptionRow({ measured_at: local(9, 41) }),
        subscriptionRow({
          source: 'opencode',
          channel: 'token',
          account: { email: 'pro@example.com', organization_name: null, organization_type: null },
          measured_at: local(9, 30),
          limits: [subscriptionLimit({ label: 'Weekly', used_fraction: 0.5 })],
        }),
      ],
    })

    const claude = section(markup, 'Claude Code')
    expect(claude).toContain('dev@example.com · Example Org · claude_max')
    expect(claude).toContain('cache')
    expect(claude).toContain('as of 09:41')
    expect(claude).toContain('5-hour window')
    const opencode = section(markup, 'OpenCode')
    expect(opencode).toContain('pro@example.com')
    expect(opencode).toContain('token')
    expect(opencode).toContain('as of 09:30')
    expect(opencode).toContain('Weekly')
  })

  it('says so when there is no Source to show', () => {
    const markup = render({ rows: [] })

    expect(markup).toContain('No source with a Subscription to read')
    expect(markup).not.toContain('<li')
  })

  it('says it is loading until the rows are read, and when they cannot be', () => {
    expect(render({ rows: null })).toContain('Loading subscriptions…')
    expect(render({ rows: null, error: 'GET failed: 500' })).toMatch(
      /role="alert"[^>]*>Could not load the subscriptions/,
    )
  })

  it('shows the reason of an unavailable Source instead of 0 %, and no gauge', () => {
    const markup = render({
      rows: [subscriptionRow({ limits: [], unavailable: { kind: 'no_cache' } })],
    })

    expect(markup).toContain('unknown: Claude Code has not cached a measurement yet')
    expect(markup).not.toContain('%')
  })

  it('says a tracked Source is being measured, and shows no "as of"', () => {
    const markup = render({
      rows: [subscriptionRow({ account: null, measured_at: null, limits: [] })],
    })

    expect(markup).toContain('measuring…')
    expect(markup).not.toContain('as of')
  })

  it('says a measurement with no recognised limit reports none', () => {
    const markup = render({ rows: [subscriptionRow({ limits: [] })] })

    expect(markup).toContain('no limit reported for this account')
  })

  it('shows nothing under an untracked Source but its switch, off', () => {
    const markup = render({
      rows: [subscriptionRow({ tracked: false, account: null, measured_at: null, limits: [] })],
    })

    expect(markup).toContain('Track subscription')
    expect(markup).not.toContain('checked=""')
    expect(markup).not.toContain('measuring')
    expect(markup).not.toContain('as of')
  })

  it("replaces the list with OpenCode's confirmation, saying what vibetrace will do", () => {
    const markup = render({
      rows: [subscriptionRow({ source: 'opencode', channel: 'token', tracked: false })],
      confirming: 'opencode',
    })

    expect(markup).toContain('Track OpenCode&#x27;s subscription?')
    expect(markup).toContain(
      'reads OpenCode&#x27;s Claude OAuth access token from `opencode.db` on each check and sends it to `api.anthropic.com/api/oauth/usage` and `/api/oauth/profile`; never stores, refreshes or writes it',
    )
    expect(markup).toContain('>Cancel</button>')
    expect(markup).not.toContain('Track subscription')
  })

  it('shows a refused change as an alert in the list', () => {
    const markup = render({ requestError: 'The request failed. Try again.' })

    expect(markup).toMatch(/role="alert"[^>]*>The request failed\. Try again\./)
  })

  it('wires the confirmation and the close button', () => {
    const onConfirm = vi.fn()
    const onCancel = vi.fn()
    const onClose = vi.fn()

    const confirmation = SubscriptionsDialogView(
      dialogProps({ confirming: 'opencode', onConfirm, onCancel }),
    )
    handler(confirmation, 'onConfirm')()
    handler(confirmation, 'onDismiss')()
    expect(onConfirm).toHaveBeenCalledTimes(1)
    expect(onCancel).toHaveBeenCalledTimes(1)

    const list = SubscriptionsDialogView(dialogProps({ onClose }))
    const close = elements(list).find((el) => el.type === 'button' && el.props.children === 'Close')
    if (close === undefined) throw new Error('no Close button')
    ;(close.props.onClick as () => void)()
    expect(onClose).toHaveBeenCalledTimes(1)
  })
})

describe('SubscriptionRowView', () => {
  function flip(input: ReactElement<Record<string, unknown>> | undefined, checked: boolean) {
    if (input === undefined) throw new Error('no switch')
    ;(input.props.onChange as (event: unknown) => void)({ target: { checked } })
  }

  function toggle(props: { tracked: boolean; pending?: boolean }) {
    const onTrack = vi.fn()
    const tree = SubscriptionRowView({
      row: subscriptionRow({ tracked: props.tracked }),
      now: NOW,
      pending: props.pending ?? false,
      onTrack,
    })
    const input = elements(tree).find((el) => el.type === 'input')
    return { input, onTrack }
  }

  it('is a switch showing whether the Source is tracked', () => {
    expect(toggle({ tracked: true }).input?.props.checked).toBe(true)
    expect(toggle({ tracked: false }).input?.props.checked).toBe(false)
    expect(toggle({ tracked: true }).input?.props.role).toBe('switch')
  })

  it('hands the new value to onTrack when the switch is flipped', () => {
    const on = toggle({ tracked: false })
    flip(on.input, true)
    expect(on.onTrack).toHaveBeenCalledWith(true)

    const off = toggle({ tracked: true })
    flip(off.input, false)
    expect(off.onTrack).toHaveBeenCalledWith(false)
  })

  it('disables the switch while its change is being sent', () => {
    expect(toggle({ tracked: true, pending: true }).input?.props.disabled).toBe(true)
    expect(toggle({ tracked: true }).input?.props.disabled).toBe(false)
  })
})
