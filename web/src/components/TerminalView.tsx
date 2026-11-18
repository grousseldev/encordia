// A Terminal's emulator (spec #72, ADR 0004): xterm fitted to its panel,
// wired to the Terminal's WebSocket. Input and output are binary messages,
// every fit sends a `resize` control message, an `exit` control message
// stops the input, and an unexpected close reconnects with a backoff once
// the Terminal is confirmed to still exist. Each connection starts by
// clearing the view: the server replays the recent output on attach, so
// keeping the old screen would show it twice. Not unit-tested (xterm and
// the WebSocket need a browser): checked by hand, the pure parts are in
// `lib/terminal.ts`.

import { FitAddon } from '@xterm/addon-fit'
import { ImageAddon } from '@xterm/addon-image'
import { Terminal } from '@xterm/xterm'
import '@xterm/xterm/css/xterm.css'
import { useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { fetchTerminal, terminalKeys } from '../lib/api'
import { UnauthorizedError } from '../lib/auth'
import {
  parseControlMessage,
  reconnectDelay,
  resizeMessage,
  terminalSocketUrl,
  terminalTheme,
} from '../lib/terminal'

export function TerminalView({ terminalId }: { terminalId: string }) {
  const queryClient = useQueryClient()
  // The frame carries `data-theme="dark"`: the Terminal stays dark in both
  // Themes (ADR 0051), and xterm reads its colours from this scope.
  const frameRef = useRef<HTMLDivElement>(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const [reconnecting, setReconnecting] = useState(false)

  useEffect(() => {
    const container = containerRef.current
    const frame = frameRef.current
    if (container === null || frame === null) return

    const term = new Terminal({
      cursorBlink: true,
      fontFamily: 'ui-monospace, Menlo, Consolas, monospace',
      fontSize: 13,
      scrollback: 5000,
      theme: terminalTheme((name) =>
        getComputedStyle(frame).getPropertyValue(name),
      ),
    })
    const fit = new FitAddon()
    term.loadAddon(fit)
    // Inline images (an oh-my-pi screenshot) in Sixel, which `serve` asks
    // the Source to use (`terminal.rs`).
    term.loadAddon(new ImageAddon())
    term.open(container)
    // xterm sends a plain `\r` for Shift+Enter, which the Sources read as
    // Enter (submit). Send the CSI u encoding of Shift+Enter instead, which
    // Claude Code and oh-my-pi both read as "insert a new line". The
    // keypress that follows the keydown is swallowed too, or xterm would
    // still send its `\r`.
    term.attachCustomKeyEventHandler((event) => {
      if (
        event.key !== 'Enter' ||
        !event.shiftKey ||
        event.ctrlKey ||
        event.altKey ||
        event.metaKey
      ) {
        return true
      }
      if (event.type === 'keydown') {
        event.preventDefault()
        term.input('\x1b[13;2u', true)
      }
      return false
    })

    const encoder = new TextEncoder()
    let socket: WebSocket | null = null
    let disposed = false
    let exited = false
    let attempt = 0
    let retryTimer: number | undefined

    // Input and control messages only go out on an open connection.
    function sendIfOpen(data: string | Uint8Array<ArrayBuffer>) {
      if (socket !== null && socket.readyState === WebSocket.OPEN) socket.send(data)
    }

    // The size the Source's interface renders at follows the panel: fit,
    // then tell the server, whether or not the size changed (a new view
    // takes the size of the last one that spoke).
    function fitAndSync() {
      fit.fit()
      sendIfOpen(resizeMessage(term.cols, term.rows))
    }

    function connect() {
      const ws = new WebSocket(terminalSocketUrl(terminalId, window.location))
      ws.binaryType = 'arraybuffer'
      socket = ws

      ws.onopen = () => {
        attempt = 0
        setReconnecting(false)
        term.reset()
        fitAndSync()
      }
      ws.onmessage = (event) => {
        if (typeof event.data === 'string') {
          const message = parseControlMessage(event.data)
          if (message?.type === 'exit') {
            exited = true
            term.options.disableStdin = true
            const code = message.exitCode === null ? 'killed' : `code ${message.exitCode}`
            term.write(`\r\n\x1b[2m[process exited: ${code}]\x1b[0m\r\n`)
          }
        } else {
          term.write(new Uint8Array(event.data as ArrayBuffer))
        }
      }
      ws.onclose = () => {
        if (disposed || exited || socket !== ws) return
        setReconnecting(true)
        retryTimer = window.setTimeout(reconnectIfStillThere, reconnectDelay(attempt++))
      }
    }

    // An unexpected close: reconnect unless the Terminal is gone (closed
    // from elsewhere, or `serve` restarted), in which case the page's own
    // query is refetched to show "terminal not found".
    async function reconnectIfStillThere() {
      try {
        const result = await fetchTerminal(terminalId)
        if (disposed) return
        if (!result.found) {
          queryClient.invalidateQueries({ queryKey: terminalKeys.detail(terminalId) })
          return
        }
        connect()
      } catch (error) {
        // A `401` cannot be fixed by retrying; anything else (`serve` is
        // down for a moment) can.
        if (disposed || error instanceof UnauthorizedError) return
        retryTimer = window.setTimeout(reconnectIfStillThere, reconnectDelay(attempt++))
      }
    }

    const input = term.onData((data) => {
      if (!exited) sendIfOpen(encoder.encode(data))
    })
    // xterm's binary channel (mouse reports in legacy encodings): raw
    // bytes, one per character code.
    const binaryInput = term.onBinary((data) => {
      if (!exited) sendIfOpen(Uint8Array.from(data, (char) => char.charCodeAt(0)))
    })
    const observer = new ResizeObserver(fitAndSync)
    observer.observe(container)
    fit.fit()
    connect()

    return () => {
      disposed = true
      window.clearTimeout(retryTimer)
      observer.disconnect()
      input.dispose()
      binaryInput.dispose()
      socket?.close()
      term.dispose()
    }
  }, [terminalId, queryClient])

  return (
    <div ref={frameRef} data-theme="dark" className="relative h-full w-full bg-canvas p-2">
      <div ref={containerRef} className="h-full w-full" />
      {reconnecting && (
        <p className="absolute top-0 right-0 rounded bg-warning px-2 py-1 text-xs text-canvas">
          Connection lost, reconnecting…
        </p>
      )}
    </div>
  )
}
