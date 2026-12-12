import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { cpSync } from 'node:fs'

export default defineConfig({
  plugins: [
    react(),
    {
      name: 'offline-pdf-data',
      apply: 'build',
      writeBundle() {
        for (const part of ['cmaps', 'standard_fonts', 'wasm']) {
          cpSync('node_modules/pdfjs-dist/' + part, 'dist/pdf/' + part, {
            recursive: true,
            filter: (path) => !path.includes('quickjs') && !path.endsWith('.wasm'),
          })
        }
      },
    },
  ],
  build: { target: 'chrome95', assetsInlineLimit: 2048, sourcemap: false },
  server: { strictPort: true },
})
