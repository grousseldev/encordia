// The access token's failure mode (spec #63, ADR 0004): the browser holds the
// token in an `HttpOnly` cookie the front cannot read, so the only sign that
// it is missing or stale is a `401` from the API. Any `401` flips one
// app-wide flag, which `Layout` turns into the "Not authorized" screen: an
// empty or failing list must never be mistaken for it.

import { useSyncExternalStore } from 'react'

/** Thrown by every API call that got a `401`. */
export class UnauthorizedError extends Error {
  constructor() {
    super('Not authorized: missing or invalid access token')
    this.name = 'UnauthorizedError'
  }
}

let unauthorized = false
const listeners = new Set<() => void>()

function notify() {
  for (const listener of listeners) listener()
}

export function markUnauthorized(): void {
  if (unauthorized) return
  unauthorized = true
  notify()
}

export function isUnauthorized(): boolean {
  return unauthorized
}

/** Clears the flag; only tests need it (a real page reload does it). */
export function resetUnauthorized(): void {
  if (!unauthorized) return
  unauthorized = false
  notify()
}

/** Whether the app got a `401` since it loaded. */
export function useUnauthorized(): boolean {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    isUnauthorized,
    isUnauthorized,
  )
}

/** TanStack Query's `retry` option: three retries as by default, except for
 * a `401`, which retrying cannot fix. */
export function shouldRetry(failureCount: number, error: unknown): boolean {
  return !(error instanceof UnauthorizedError) && failureCount < 3
}
