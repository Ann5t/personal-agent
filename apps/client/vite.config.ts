import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

export default defineConfig({
  plugins: [react()],
  build: { target: 'chrome95', assetsInlineLimit: 2048, sourcemap: false },
  server: { strictPort: true },
})
