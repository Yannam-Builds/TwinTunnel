import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

// In the browser (development and screenshot checks) the UI talks to the dev server, which runs
// the same engine the Windows app embeds. Inside the app it calls Tauri directly.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: { port: 5173, strictPort: true, proxy: { '/api': 'http://127.0.0.1:7979' } },
  build: { chunkSizeWarningLimit: 2000, target: 'es2021' },
})
