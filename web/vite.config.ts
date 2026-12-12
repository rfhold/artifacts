import { svelte } from '@sveltejs/vite-plugin-svelte'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  plugins: [svelte()],
  server: { proxy: { '/artifacts.v1.': 'http://127.0.0.1:8080', '/shells/': 'http://127.0.0.1:8080' } },
})
