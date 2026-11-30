import { resolve } from 'node:path'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

// Interfaz de Silo Browser. Tauri la sirve desde dist/ en el build y desde este servidor en dev.
// La CSP vive en src-tauri/tauri.conf.json: Tauri la aplica y añade los nonces de sus scripts.
export default defineConfig({
  root: resolve(__dirname, 'src/renderer'),
  resolve: {
    alias: { '@shared': resolve(__dirname, 'src/shared'), '@': resolve(__dirname, 'src/renderer/src') }
  },
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: {
    outDir: resolve(__dirname, 'dist'),
    emptyOutDir: true,
    minify: 'esbuild',
    sourcemap: false,
    // WebKit de macOS 10.15 y WebKitGTK de Ubuntu 22.04.
    target: ['safari14', 'chrome105']
  }
})
