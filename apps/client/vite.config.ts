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
  // Android can ship an older WebView independently of the OS version.
  // Transform both the application and its dependencies.
  build: { target: 'chrome79', cssTarget: 'chrome79', assetsInlineLimit: 2048, sourcemap: false },
  worker: {
    format: 'es',
    // PDF.js imports the same script when module workers aren't available.
    plugins: () => [
      {
        name: 'pdf-worker-exports',
        options: (options) => ({ ...options, preserveEntrySignatures: 'strict' }),
      },
    ],
  },
  server: { strictPort: true },
})
