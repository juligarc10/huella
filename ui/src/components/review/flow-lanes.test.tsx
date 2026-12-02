import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'

import { flowsOf } from '@/lib/flows'
import { review, type Row, steps as build } from '@/test/fixtures'

import { FlowLanes, FlowPicker, lanesOf } from './flow-lanes'

/** Dos endpoints independientes. */
function twoFlows() {
  return review({
    steps: build([
      ['OrderController.create', 'method', 'flow', 'OrderController.java', ['OrderService.create']],
      ['OrderService.create', 'method', 'flow', 'OrderService.java', []],
      ['InvoiceController.list', 'method', 'flow', 'InvoiceController.java', ['InvoiceService.list']],
      ['InvoiceService.list', 'method', 'flow', 'InvoiceService.java', []],
    ]),
  })
}

/** Un solo flujo, `main`, demasiado largo: dos ramas de 25 pasos. */
function oneLongFlow() {
  const rows: Row[] = [['main', 'function', 'flow', 'main.ts', ['a0', 'b0']]]
  for (const branch of ['a', 'b']) {
    for (let i = 0; i < 25; i++) rows.push([`${branch}${i}`, 'function', 'flow', `${branch}.ts`, i < 24 ? [`${branch}${i + 1}`] : []])
  }
  return review({ steps: build(rows) })
}

const lanes = (data: ReturnType<typeof review>) => lanesOf(data, flowsOf(data.steps))

describe('FlowLanes', () => {
  it('con varios flujos, dice cuántos independientes hay', () => {
    const data = twoFlows()
    render(<FlowLanes review={data} lanes={lanes(data)} active={null} onPick={() => {}} />)
    expect(screen.getByRole('heading', { name: 'Esta tarea tiene 2 flujos independientes' })).toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: 'Revisar este flujo' })).toHaveLength(2)
  })

  it('con un solo flujo largo, no lo llama «independientes»: son partes', () => {
    const data = oneLongFlow()
    render(<FlowLanes review={data} lanes={lanes(data)} active={null} onPick={() => {}} />)
    expect(screen.getByRole('heading', { name: 'Esta tarea es un solo flujo largo: revísalo en 2 partes' })).toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: 'Revisar esta parte' })).toHaveLength(2)
    expect(screen.queryByText(/independientes/)).not.toBeInTheDocument()
  })

  it('avisa del carril pulsado', async () => {
    const data = twoFlows()
    const onPick = vi.fn()
    render(<FlowLanes review={data} lanes={lanes(data)} active={null} onPick={onPick} />)
    await userEvent.click(screen.getAllByRole('button', { name: 'Revisar este flujo' })[1])
    expect(onPick).toHaveBeenCalledWith(1)
  })
})

describe('FlowPicker', () => {
  it('cambia de flujo y vuelve a «Todo»', async () => {
    const user = userEvent.setup()
    const data = twoFlows()
    const all = lanes(data)
    const onPick = vi.fn()
    const { rerender } = render(<FlowPicker review={data} lanes={all} active={null} onPick={onPick} />)

    await user.click(screen.getByRole('combobox', { name: 'Flujo que se revisa' }))
    await user.click(screen.getByRole('option', { name: new RegExp(`^${all[1].name}`) }))
    expect(onPick).toHaveBeenLastCalledWith(1)

    rerender(<FlowPicker review={data} lanes={all} active={1} onPick={onPick} />)
    await user.click(screen.getByRole('combobox', { name: 'Flujo que se revisa' }))
    await user.click(screen.getByRole('option', { name: /^Todo/ }))
    expect(onPick).toHaveBeenLastCalledWith(null)
  })

  it('no sale si la tarea es un solo flujo', () => {
    const data = review({
      steps: build([
        ['main', 'function', 'flow', 'main.ts', ['a']],
        ['a', 'function', 'flow', 'a.ts', []],
      ]),
    })
    render(<FlowPicker review={data} lanes={lanes(data)} active={null} onPick={() => {}} />)
    expect(screen.queryByRole('combobox')).not.toBeInTheDocument()
  })
})
