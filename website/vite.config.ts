import { cloudflare } from '@cloudflare/vite-plugin'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [cloudflare()],
  build: {
    rolldownOptions: {
      input: ['index.html', 'inspector.html', 'faktory.html', 'todo.html', 'docs.html', 'comments.html', 'feedback.html'],
    },
  },
})
