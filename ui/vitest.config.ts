import { defineConfig, mergeConfig } from 'vitest/config'

import vite from './vite.config.ts'

// Los tests usan la misma config que la app (el alias `@`, React) en un DOM de jsdom.
export default mergeConfig(
  vite,
  defineConfig({
    test: {
      environment: 'jsdom',
      setupFiles: ['./src/test/setup.ts'],
      include: ['src/**/*.test.{ts,tsx}'],
    },
  }),
)
