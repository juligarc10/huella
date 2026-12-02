import { render, screen, within } from '@testing-library/react'
import { describe, expect, it } from 'vitest'

import { chapter, steps as build, storyline } from '@/test/fixtures'

import { Trail } from './trail'

const steps = build([
  ['OrderController.create', 'method', 'flow', 'OrderController.java', []],
  ['OrderService.create', 'method', 'flow', 'OrderService.java', []],
  ['InvoiceController.list', 'method', 'flow', 'InvoiceController.java', []],
  ['OrderServiceTest.creates', 'test', 'test', 'OrderServiceTest.java', []],
])
const story = storyline({
  chapters: [
    chapter({ title: 'Pedidos', steps: [0, 1] }),
    chapter({ title: 'Facturas', steps: [2] }),
    chapter({ title: 'Tests', kind: 'test', steps: [3] }),
  ],
})

function trail(scope?: (step: number) => boolean) {
  const noop = () => {}
  return render(
    <Trail
      story={story}
      steps={steps}
      slide={{ kind: 'cover' }}
      visible={() => true}
      scope={scope}
      position={null}
      status={null}
      refreshing={false}
      onRefresh={noop}
      points={[]}
      since={null}
      onSince={noop}
      onCover={noop}
      onClosing={noop}
      onChapter={noop}
      onStep={noop}
    />,
  )
}

/** Las pisadas del rastro: todos sus botones menos «Portada» y «Cierre». */
const footprints = () => within(screen.getByRole('navigation', { name: 'Rastro de la revisión' })).getAllByRole('button').length - 2
const chapters = () => within(screen.getByRole('combobox')).getAllByRole('option').map((option) => option.textContent)

describe('Trail', () => {
  it('sin flujo elegido, dibuja todos los pasos y capítulos', () => {
    trail()
    expect(footprints()).toBe(4)
    expect(chapters()).toEqual(expect.arrayContaining([expect.stringContaining('Pedidos'), expect.stringContaining('Facturas')]))
  })

  it('con un flujo elegido, solo lo suyo: ni los pasos ni los capítulos de fuera', () => {
    // El flujo de pedidos, con su test.
    const mine = new Set([0, 1, 3])
    trail((index) => mine.has(index))
    expect(footprints()).toBe(3)
    expect(chapters().some((text) => text?.includes('Facturas'))).toBe(false)
    expect(screen.getByText('tests')).toBeInTheDocument()
  })
})
