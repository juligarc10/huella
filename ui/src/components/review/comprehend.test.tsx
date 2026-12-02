import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'

import { chapter, review, steps as build, storyline } from '@/test/fixtures'
import { renderWithQueries } from '@/test/render'

import { Comprehend } from './comprehend'

/** Una tarea con dos flujos independientes: crear un pedido y listar facturas. El servicio de facturas es obligatorio. */
function twoFlows() {
  const steps = build([
    ['OrderController.create', 'method', 'flow', 'OrderController.java', ['OrderService.create']],
    ['OrderService.create', 'method', 'flow', 'OrderService.java', []],
    ['InvoiceController.list', 'method', 'flow', 'InvoiceController.java', ['InvoiceService.list']],
    ['InvoiceService.list', 'method', 'flow', 'InvoiceService.java', []],
  ])
  steps[3] = { ...steps[3], triage: { level: 'must', findings: [] } }
  return review({
    steps,
    storyline: storyline({ chapters: [chapter({ title: 'Pedidos', steps: [0, 1] }), chapter({ title: 'Facturas', steps: [2, 3] })] }),
  })
}

/** «Investigar» de mentira: dice qué carril y qué paso le llegan, y deja cambiar el carril, como el selector de la presentación. */
const investigateStub = () =>
  vi.fn((lane: number | null, onLane: (lane: number | null) => void, step: number | null) => (
    <div>
      <p>
        Investigando el carril {lane ?? 'todos'} desde el paso {step ?? 'ninguno'}
      </p>
      <button type="button" onClick={() => onLane(0)}>
        Cambiar al primero
      </button>
    </div>
  ))

/** «Recorrer» de mentira: un enlace al paso 2, como «Revisar este paso» de una parada. */
const walkStub = (onStep: (index: number) => void) => (
  <button type="button" onClick={() => onStep(2)}>
    Revisar este paso
  </button>
)

function show(props: { onStep?: (index: number) => void } = {}) {
  return renderWithQueries(
    <Comprehend review={twoFlows()} session="task:TEST-1" walk={walkStub} investigate={investigateStub()} onStep={props.onStep ?? (() => {})} />,
  )
}

const moments = () => screen.getByRole('navigation', { name: 'Momentos de la revisión' })
const current = () => moments().querySelector('[aria-current="step"]')
const toMoment = (user: ReturnType<typeof userEvent.setup>, name: RegExp) => user.click(within(moments()).getByRole('button', { name }))

describe('Comprender', () => {
  it('empieza en «Orientar» y avanza con «Sigue»', async () => {
    const user = userEvent.setup()
    show()
    expect(current()).toHaveTextContent('Orientar')
    await user.click(screen.getByRole('button', { name: /Sigue: Predecir/ }))
    expect(current()).toHaveTextContent('Predecir')
  })

  // El fallo de #70: «Revisar este flujo» no llevaba a ninguna parte.
  it('«Revisar este flujo» lleva a «Investigar» con ese flujo elegido', async () => {
    const user = userEvent.setup()
    show()
    const cards = screen.getAllByRole('button', { name: 'Revisar este flujo' })
    expect(cards).toHaveLength(2)
    await user.click(cards[1])
    expect(current()).toHaveTextContent('Investigar')
    expect(screen.getByText('Investigando el carril 1 desde el paso ninguno')).toBeInTheDocument()
  })

  it('lo que se elige en «Investigar» se ve al volver a «Orientar»', async () => {
    const user = userEvent.setup()
    show()
    await user.click(screen.getAllByRole('button', { name: 'Revisar este flujo' })[1])
    await user.click(screen.getByRole('button', { name: 'Cambiar al primero' }))
    await toMoment(user, /Orientar/)
    expect(screen.getByRole('button', { name: 'Viendo esto' })).toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: 'Revisar este flujo' })).toHaveLength(1)
  })

  // Punto 8: un enlace a un paso no saca de «Comprender» a la vista por pasos.
  it('un enlace a un paso lo abre en «Investigar», sin salir de «Comprender»', async () => {
    const user = userEvent.setup()
    const onStep = vi.fn()
    show({ onStep })
    await toMoment(user, /Explicar y decidir/)
    // El paso obligatorio sin veredicto: InvoiceService.list.
    await user.click(screen.getByTitle('Abrirlo en «Investigar»'))
    expect(current()).toHaveTextContent('Investigar')
    expect(screen.getByText('Investigando el carril todos desde el paso 3')).toBeInTheDocument()
    expect(onStep).toHaveBeenCalledWith(3)
  })

  it('si el paso es de otro flujo, se quita el flujo elegido', async () => {
    const user = userEvent.setup()
    show()
    // Se elige el flujo de pedidos y se pide abrir un paso de facturas.
    await user.click(screen.getAllByRole('button', { name: 'Revisar este flujo' })[0])
    expect(screen.getByText(/carril 0/)).toBeInTheDocument()
    await toMoment(user, /Explicar y decidir/)
    await user.click(screen.getByTitle('Abrirlo en «Investigar»'))
    expect(screen.getByText('Investigando el carril todos desde el paso 3')).toBeInTheDocument()
  })

  it('en «Recorrer», «Revisar este paso» lo abre en «Investigar»', async () => {
    const user = userEvent.setup()
    show()
    await toMoment(user, /Recorrer/)
    await user.click(screen.getByRole('button', { name: 'Revisar este paso' }))
    expect(current()).toHaveTextContent('Investigar')
    expect(screen.getByText('Investigando el carril todos desde el paso 2')).toBeInTheDocument()
  })

  it('al volver a «Comprender» (desde «Pasos»), se sigue en el mismo momento y flujo', async () => {
    const user = userEvent.setup()
    const { unmount } = show()
    await user.click(screen.getAllByRole('button', { name: 'Revisar este flujo' })[1])
    await toMoment(user, /Comprobar/)
    unmount()

    show()
    expect(current()).toHaveTextContent('Comprobar')
    await toMoment(user, /Investigar/)
    expect(screen.getByText('Investigando el carril 1 desde el paso ninguno')).toBeInTheDocument()
  })
})
