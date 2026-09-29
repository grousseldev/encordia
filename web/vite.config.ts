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
        // Rewrites `Host` to the server's own.
        changeOrigin: true,
        // The proxy adds the token to what it forwards, so it must never
        // forward a request from another web page: an `Origin` that is
        // not this dev server's own is refused.
        bypass(req, res) {
          const origin = req.headers.origin
          if (origin === undefined || origin === `http://${req.headers.host}`) {
            return undefined
          }
          if (res === undefined) return false
          res.statusCode = 403
          res.end('vibetrace dev proxy: foreign Origin refused')
          // A string keeps the request URL; Vite sees the response as
          // already ended and forwards nothing.
          return req.url
        },
        configure(proxy) {
          proxy.on('proxyReq', (proxyReq) => {
            if (proxyReq.getHeader('origin') !== undefined) {
              proxyReq.setHeader('origin', apiTarget)
            }
            if (token) proxyReq.setHeader('authorization', `Bearer ${token}`)
          })
        },
      },
    },
  },
  test: {
    environment: 'node',
  },
})
