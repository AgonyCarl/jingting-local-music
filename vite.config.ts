import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

/**
 * Vite 配置。
 *
 * - `build.outDir = dist`：Tauri 通过 `frontendDist: "../dist"` 嵌入产物；
 * - `server.port = 1420`：与 `src-tauri/tauri.conf.json` 的 `build.devUrl` 保持一致；
 * - 不配置任何远程资源代理，前端产物全部本地打包（零联网）。
 */
export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  server: {
    port: 1420,
    strictPort: true,
  },
  preview: {
    port: 1420,
    strictPort: true,
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    reportCompressedSize: true,
  },
})
