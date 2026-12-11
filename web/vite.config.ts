import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// 后端地址与 `dstjit serve` 的默认监听一致（127.0.0.1:8087）。
// 走 dev proxy 而不是 CORS：浏览器看到的始终是同一个源。
const BACKEND = process.env.DSTJIT_BACKEND ?? 'http://127.0.0.1:8087'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy: {
      '/api': { target: BACKEND, changeOrigin: false },
    },
  },
  build: {
    outDir: 'dist',
    sourcemap: false,
  },
})
