import type { ClientRequest } from 'node:http'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

// `vibetrace serve`'s address: the dev proxy's target, and the `Host` and
// `Origin` its security layer expects (ADR 0004).
const apiTarget = 'http://127.0.0.1:4317'

// The access token, from the developer's environment: `serve` prints it in
// its link (`?token=`), `vibetrace token rotate` replaces it. The proxy
// sends it as `Authorization: Bearer`, since the browser has no cookie for
// this dev server.
const token = process.env.VIBETRACE_TOKEN
if (!token) {
  console.warn(
    'VIBETRACE_TOKEN is not set: every /api call will answer 401. ' +
      'Export the token from the link `vibetrace serve` printed.',
  )
}

// In dev, the UI runs on Vite's server and calls the Rust server
// (`vibetrace serve`) through this proxy; in production, the front is
// built (`npm run build`) and embedded in the Rust binary instead.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    proxy: {
      '/api': {
        target: apiTarget,
        // Rewrites `Host` to the server's own, on HTTP requests and on the
        // Terminal WebSocket's upgrade alike.
        changeOrigin: true,
        // The Terminal's WebSocket (`/api/terminals/{id}/ws`).
        ws: true,
        // The proxy adds the token to what it forwards, so it must never
        // forward a request from another web page: an `Origin` that is
        // not this dev server's own is refused. Vite calls this for a
        // WebSocket upgrade too, with no `res` but the raw socket.
        bypass(req, res) {
          const origin = req.headers.origin
          if (origin === undefined || origin === `http://${req.headers.host}`) {
            return undefined
          }
          const refusal = 'vibetrace dev proxy: foreign Origin refused'
          if (res === undefined) {
            req.socket.end(`HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n${refusal}`)
          } else {
            res.statusCode = 403
            res.end(refusal)
          }
          // A string keeps the request URL; Vite sees the response as
          // already ended and forwards nothing.
          return req.url
        },
        configure(proxy) {
          // What both kinds of outgoing request get: `serve`'s own
          // `Origin` in place of this dev server's (the browser sends one
          // on every WebSocket handshake), and the token.
          function authenticate(proxyReq: ClientRequest) {
            if (proxyReq.getHeader('origin') !== undefined) {
              proxyReq.setHeader('origin', apiTarget)
            }
            if (token) proxyReq.setHeader('authorization', `Bearer ${token}`)
          }
          proxy.on('proxyReq', authenticate)
          proxy.on('proxyReqWs', authenticate)
        },
      },
    },
  },
  test: {
    environment: 'node',
  },
})
