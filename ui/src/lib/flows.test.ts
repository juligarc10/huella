import { describe, expect, it } from 'vitest'

import { type Row, steps as build } from '@/test/fixtures'

import { flowsOf } from './flows'

const names = (all: ReturnType<typeof build>, indices: number[]) => indices.map((index) => all[index].symbol).sort()

describe('flowsOf', () => {
  it('separa dos endpoints aunque compartan utilidades, que van a común', () => {
    const steps = build([
      ['OrderController.create', 'method', 'flow', 'OrderController.java', ['OrderService.create', 'Money']],
      ['OrderService.create', 'method', 'flow', 'OrderService.java', ['format', 'MAX_ITEMS', 'Money']],
      ['MAX_ITEMS', 'variable', 'flow', 'OrderService.java', []],
      ['InvoiceController.list', 'method', 'flow', 'InvoiceController.java', ['InvoiceService.list', 'Money']],
      ['InvoiceService.list', 'method', 'flow', 'InvoiceService.java', ['format', 'Money']],
      ['ReportJob.run', 'method', 'flow', 'ReportJob.java', ['format']],
      ['format', 'function', 'flow', 'Format.java', []],
      ['Money', 'class', 'flow', 'Money.java', []],
      ['Mailer', 'class', 'flow', 'Mailer.java', ['Mailer.Mailer']],
      ['Mailer.Mailer', 'method', 'flow', 'Mailer.java', []],
      ['OrderServiceTest.creates', 'test', 'test', 'OrderServiceTest.java', ['OrderService.create']],
    ])
    const { flows, shared } = flowsOf(steps)
    const real = flows.filter((flow) => flow.steps.filter((index) => steps[index].role === 'flow').length >= 2)

    expect(real.map((flow) => steps[flow.entry].symbol).sort()).toEqual(['InvoiceController.list', 'OrderController.create'])
    // La constante va con quien la usa y el test, con lo que prueba.
    const order = real.find((flow) => steps[flow.entry].symbol === 'OrderController.create')
    expect(names(steps, order?.steps ?? [])).toEqual(['MAX_ITEMS', 'OrderController.create', 'OrderService.create', 'OrderServiceTest.creates'])
    // Lo que llaman 3 o más clases distintas no une flujos.
    expect(names(steps, shared)).toEqual(['Money', 'format'])
  })

  it('no toma un constructor sin llamantes por la entrada de un flujo (lo crea el framework)', () => {
    const steps = build([
      ['Mailer', 'class', 'flow', 'Mailer.java', ['Mailer.Mailer']],
      ['Mailer.Mailer', 'method', 'flow', 'Mailer.java', []],
    ])
    const { flows } = flowsOf(steps)
    expect(flows.every((flow) => steps[flow.entry].symbol !== 'Mailer.Mailer' || flow.steps.length < 2)).toBe(true)
  })

  it('parte un flujo largo por sus ramas, y cada parte dice de qué flujo es', () => {
    const rows: Row[] = [['main', 'function', 'flow', 'main.ts', ['a0', 'b0']]]
    for (const branch of ['a', 'b']) {
      for (let i = 0; i < 25; i++) rows.push([`${branch}${i}`, 'function', 'flow', `${branch}.ts`, i < 24 ? [`${branch}${i + 1}`] : []])
    }
    const steps = build(rows)
    const { flows } = flowsOf(steps)

    expect(flows).toHaveLength(2)
    expect(flows.every((flow) => flow.of === 0)).toBe(true)
    expect(flows.map((flow) => flow.steps.length).sort()).toEqual([25, 26])
    // Ningún paso se pierde al partir.
    expect(flows.flatMap((flow) => flow.steps).sort((a, b) => a - b)).toEqual(steps.map((step) => step.index))
  })

  it('deja entero un flujo corto', () => {
    const steps = build([
      ['main', 'function', 'flow', 'main.ts', ['a', 'b']],
      ['a', 'function', 'flow', 'a.ts', []],
      ['b', 'function', 'flow', 'b.ts', []],
    ])
    const { flows } = flowsOf(steps)
    expect(flows).toHaveLength(1)
    expect(flows[0].of).toBeUndefined()
    expect(steps[flows[0].entry].symbol).toBe('main')
  })
})
