import { defineConfig } from 'vite'
import solid from 'vite-plugin-solid'

export default defineConfig({
  base: './',
  plugins: [solid()],
  resolve: { alias: [{ find: /^shell:dot$/, replacement: '@artifacts/dot/dot' }] },
})
