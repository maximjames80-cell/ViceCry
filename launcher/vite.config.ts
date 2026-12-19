import { defineConfig } from 'vite'

// Tauri's Vite conventions: a fixed dev port the desktop shell points at,
// no console clearing, the build artifacts beside src-tauri's frontendDist.
export default defineConfig({
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
  },
  envPrefix: ['VITE_', 'TAURI_ENV_'],
  build: {
    outDir: 'dist',
    // WebView2 is evergreen Chromium: a modern target skips most transpiling
    // and keeps the first-paint bundle lean for a fast time-to-splash.
    target: 'chrome120',
    minify: 'esbuild',
    sourcemap: false,
    reportCompressedSize: false,
    // No module-preload polyfill: the entry chunk is a single local file and
    // the locale chunks load after the shell is on screen anyway.
    modulePreload: { polyfill: false },
  },
})
