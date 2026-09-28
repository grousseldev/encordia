import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

// In dev, the UI runs on Vite's server and calls the Rust server
// (`vibetrace serve`, milestone 2) through this proxy.
// In production, the built files are embedded in the Rust binary.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    proxy: {
      '/api': 'http://127.0.0.1:4317',
    },
  },
  test: {
    environment: 'node',
  },
})
