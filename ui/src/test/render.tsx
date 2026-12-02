import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render } from '@testing-library/react'
import type { ReactNode } from 'react'
import { vi } from 'vitest'

/**
 * Pinta con lo que la app pone alrededor: las consultas de React Query. La API no
 * existe en los tests: cualquier petición responde vacía, para que lo que pide datos
 * al montarse (el tiempo por momento, los términos que repasar) no falle.
 */
export function renderWithQueries(ui: ReactNode) {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async () => new Response('{}', { status: 200, headers: { 'content-type': 'application/json' } }))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>)
}
