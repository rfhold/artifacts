import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'

export default defineConfig({
  base: './',
  plugins: [svelte()],
  resolve: { alias: [{ find: /^shell:dot$/, replacement: '@artifacts/dot/dot' }] },
})
