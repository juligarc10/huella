import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'

import { chapter, review, steps as build, storyline } from '@/test/fixtures'
import { renderWithQueries } from '@/test/render'

import { Comprehend } from './comprehend'

/** Una tarea con dos flujos independientes: crear un pedido y listar facturas. */
function twoFlows() {
  const steps = build([
    ['OrderController.create', 'method', 'flow', 'OrderController.java', ['OrderService.create']],
    ['OrderService.create', 'method', 'flow', 'OrderService.java', []],
    ['InvoiceController.list', 'method', 'flow', 'InvoiceController.java', ['InvoiceService.list']],
    ['InvoiceService.list', 'method', 'flow', 'InvoiceService.java', []],
  ])
  return review({
    steps,
    storyline: storyline({ chapters: [chapter({ title: 'Pedidos', steps: [0, 1] }), chapter({ title: 'Facturas', steps: [2, 3] })] }),
  })
}

/** «Investigar» de mentira: dice qué carril le llega y deja cambiarlo, como el selector de la presentación. */
function investigateStub() {
  return vi.fn((lane: number | null, onLane: (lane: number | null) => void) => (
    <div>
      <p>Investigando el carril {lane ?? 'todos'}</p>
      <button type="button" onClick={() => onLane(0)}>
        Cambiar al primero
      </button>
    </div>
  ))
}

const current = () => screen.getByRole('navigation', { name: 'Momentos de la revisión' }).querySelector('[aria-current="step"]')

describe('Comprender', () => {
  it('empieza en «Orientar» y avanza con «Sigue»', async () => {
    const user = userEvent.setup()
    renderWithQueries(<Comprehend review={twoFlows()} session="task:TEST-1" walk={<p>recorrido</p>} investigate={investigateStub()} onStep={() => {}} />)

    expect(current()).toHaveTextContent('Orientar')
    await user.click(screen.getByRole('button', { name: /Sigue: Predecir/ }))
    expect(current()).toHaveTextContent('Predecir')
  })

  // El fallo de #70: «Revisar este flujo» no llevaba a ninguna parte.
  it('«Revisar este flujo» lleva a «Investigar» con ese flujo elegido', async () => {
    const user = userEvent.setup()
    const investigate = investigateStub()
    renderWithQueries(<Comprehend review={twoFlows()} session="task:TEST-1" walk={null} investigate={investigate} onStep={() => {}} />)

    const cards = screen.getAllByRole('button', { name: 'Revisar este flujo' })
    expect(cards).toHaveLength(2)
    await user.click(cards[1])

    expect(current()).toHaveTextContent('Investigar')
    expect(screen.getByText('Investigando el carril 1')).toBeInTheDocument()
  })

  it('lo que se elige en «Investigar» se ve al volver a «Orientar»', async () => {
    const user = userEvent.setup()
    renderWithQueries(<Comprehend review={twoFlows()} session="task:TEST-1" walk={null} investigate={investigateStub()} onStep={() => {}} />)

    await user.click(screen.getAllByRole('button', { name: 'Revisar este flujo' })[1])
    await user.click(screen.getByRole('button', { name: 'Cambiar al primero' }))
    await user.click(within(screen.getByRole('navigation', { name: 'Momentos de la revisión' })).getByRole('button', { name: /Orientar/ }))

    // La tarjeta del primer flujo es la que se está viendo.
    expect(screen.getByRole('button', { name: 'Viendo esto' })).toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: 'Revisar este flujo' })).toHaveLength(1)
  })
})
