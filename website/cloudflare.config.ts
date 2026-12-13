import { defineConfig } from 'cf/config'

export default defineConfig({
  worker: {
    name: 'artifacts-website',
    compatibilityDate: '2026-12-01',
    domains: ['artifacts.rholden.dev'],
  },
})
