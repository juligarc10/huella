import type { ReviewStep } from '@/lib/api'

/**
 * Los flujos independientes de una revisión: grupos de pasos que se llaman entre
 * sí y no tocan a los demás (un endpoint, un job programado, un consumidor de
 * eventos). Sale del grafo de llamadas entre pasos (`calls`), sin modelo.
 */
export interface Flow {
  /** El paso por el que se entra: al que nadie del grupo llama. */
  entry: number
  /** Pasos del flujo, en el orden de la revisión, con los tests que lo prueban. */
  steps: number[]
}

export function flowsOf(steps: ReviewStep[]): Flow[] {
  const code = steps.filter((step) => step.role === 'flow')
  const inCode = new Set(code.map((step) => step.index))
  // Unión de conjuntos: cada llamada entre pasos de código los junta.
  const parent = new Map(code.map((step) => [step.index, step.index]))
  const find = (index: number): number => {
    let root = index
    while (parent.get(root) !== root) root = parent.get(root) ?? root
    parent.set(index, root)
    return root
  }
  // Solo las llamadas a métodos y funciones juntan: usar el mismo tipo (un DTO,
  // una entidad) no hace que dos endpoints sean un mismo flujo.
  const callable = (index: number) => ['method', 'function'].includes(String(steps[index]?.kind).toLowerCase())
  for (const step of code) {
    for (const called of step.calls) {
      if (inCode.has(called) && callable(called)) parent.set(find(called), find(step.index))
    }
  }
  // Lo que no llama ni es llamado (los campos de una clase, un record) va con
  // los métodos de su misma clase, si los hay.
  const owner = (step: ReviewStep) => `${step.path}#${step.symbol?.split(/[.#:]/)[0] ?? ''}`
  const byClass = new Map<string, number>()
  for (const step of code) if (callable(step.index)) byClass.set(owner(step), find(step.index))
  for (const step of code) {
    const home = byClass.get(owner(step))
    if (!callable(step.index) && home !== undefined && find(step.index) === step.index) parent.set(step.index, home)
  }
  const groups = new Map<number, number[]>()
  for (const step of code) {
    const root = find(step.index)
    groups.set(root, [...(groups.get(root) ?? []), step.index])
  }
  const flows = [...groups.values()].map((members): Flow => {
    const called = new Set(members.flatMap((index) => steps[index]?.calls ?? []))
    const entry = members.find((index) => !called.has(index)) ?? members[0]
    return { entry, steps: [...members] }
  })
  // Los tests, con el flujo al que llaman.
  for (const test of steps.filter((step) => step.role === 'test')) {
    for (const flow of flows) {
      if (test.calls.some((called) => flow.steps.includes(called))) flow.steps.push(test.index)
    }
  }
  for (const flow of flows) flow.steps.sort((a, b) => a - b)
  return flows.sort((a, b) => a.entry - b.entry)
}
