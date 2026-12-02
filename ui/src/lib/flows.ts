import type { ReviewStep } from '@/lib/api'

/**
 * Los flujos independientes de una revisión: grupos de pasos que se llaman entre
 * sí y no tocan a los demás (un endpoint, un job programado, un consumidor de
 * eventos). Sale del grafo de llamadas entre pasos (`calls`), sin modelo.
 */
export interface Flow {
  /** El paso por el que se entra: una función o un método al que nadie del grupo llama. */
  entry: number
  /** Pasos del flujo, en el orden de la revisión, con los tests que lo prueban. */
  steps: number[]
  /** Si es una parte de un flujo largo: la entrada de ese flujo. */
  of?: number
}

export interface Flows {
  flows: Flow[]
  /** Lo que usan muchos sitios (utilidades, tipos comunes): no es de ningún flujo. */
  shared: number[]
}

/** Llamado desde tantas clases o ficheros distintos, es código común: unir a través de él juntaría todo. */
const SHARED_CALLERS = 3
/** Un flujo con más pasos que estos se revisa por partes. */
const LONG_FLOW = 40
/** Una parte con menos pasos que estos se junta con otra. */
const SMALL_PART = 5
/** Cuántos niveles se baja como mucho para partir un flujo. */
const MAX_DEPTH = 4

const callableKinds = ['method', 'function']

/** El constructor de una clase: `C.constructor` en TypeScript, `C.C` en Java o C#. Devuelve el nombre de la clase. */
function constructorOf(symbol: string | null | undefined): string | null {
  const match = symbol?.match(/^(.*?)([^.]+)\.(constructor|[^.]+)$/)
  if (!match) return null
  const [, prefix, owner, member] = match
  return member === 'constructor' || member === owner ? prefix + owner : null
}

export function flowsOf(steps: ReviewStep[]): Flows {
  const code = steps.filter((step) => step.role === 'flow')
  const inCode = new Set(code.map((step) => step.index))
  const callable = (index: number) => callableKinds.includes(String(steps[index]?.kind).toLowerCase())
  // La clase de un paso (o su fichero, si no está en una): `Clase.metodo` → `ruta#Clase`.
  const owner = (index: number) => `${steps[index]?.path}#${steps[index]?.symbol?.split(/[.#:]/)[0] ?? ''}`
  const calls = callsOf(steps)
  // Por dónde se entra: una función o un método al que nadie llama. Un constructor al que
  // nadie llama no es una entrada: lo crea el framework (un bean de Spring, un componente).
  const opening = (index: number) => callable(index) && constructorOf(steps[index]?.symbol) === null

  const callers = new Map<number, number[]>()
  for (const step of code) for (const called of calls(step.index)) if (inCode.has(called)) callers.set(called, [...(callers.get(called) ?? []), step.index])
  const shared = new Set(code.filter((step) => new Set((callers.get(step.index) ?? []).map(owner)).size >= SHARED_CALLERS).map((step) => step.index))

  // Unión de conjuntos: cada llamada entre pasos de código los junta.
  const parent = new Map(code.map((step) => [step.index, step.index]))
  const find = (index: number): number => {
    let root = index
    while (parent.get(root) !== root) root = parent.get(root) ?? root
    parent.set(index, root)
    return root
  }
  const join = (a: number, b: number) => parent.set(find(a), find(b))
  const mine = code.filter((step) => !shared.has(step.index))

  // Solo las llamadas a métodos y funciones juntan: usar el mismo tipo (un DTO,
  // una entidad) no hace que dos endpoints sean un mismo flujo.
  for (const step of mine) for (const called of calls(step.index)) if (inCode.has(called) && callable(called) && !shared.has(called)) join(called, step.index)
  // Lo que no llama ni es llamado (los campos de una clase, un record) va con
  // los métodos de su misma clase, si los hay.
  const byClass = new Map<string, number>()
  for (const step of mine) if (callable(step.index)) byClass.set(owner(step.index), find(step.index))
  for (const step of mine) {
    const home = byClass.get(owner(step.index))
    if (!callable(step.index) && home !== undefined && find(step.index) === step.index) join(step.index, home)
  }
  // Una constante o un tipo va con quien lo usa, si todos los que lo usan son del mismo flujo.
  for (const step of mine) {
    if (callable(step.index) || find(step.index) !== step.index) continue
    const homes = new Set((callers.get(step.index) ?? []).filter((caller) => !shared.has(caller)).map(find))
    if (homes.size === 1) join(step.index, [...homes][0])
  }

  const groups = new Map<number, number[]>()
  for (const step of mine) {
    const root = find(step.index)
    groups.set(root, [...(groups.get(root) ?? []), step.index])
  }
  // Un flujo de verdad tiene algo a lo que nadie llama: `main`, un endpoint, un evento.
  // Un grupo sin eso (a todos sus pasos los llama alguien) es una pieza de quien lo usa:
  // si lo usa un solo flujo, va con él; si solo lo usa código común, o varios flujos, es común.
  for (const [root, members] of [...groups]) {
    const inside = new Set(members)
    const outside = members.flatMap((index) => callers.get(index) ?? []).filter((caller) => !inside.has(caller))
    const ownEntry = members.some((index) => opening(index) && (callers.get(index) ?? []).length === 0)
    if (ownEntry) continue
    // Nadie del cambio lo usa (una implementación que inyecta el framework): no es un flujo, va suelto.
    if (outside.length === 0) {
      groups.delete(root)
      for (const index of members) groups.set(index, [index])
      continue
    }
    const homes = new Set(outside.filter((caller) => !shared.has(caller)).map(find).filter((home) => home !== root))
    if (homes.size === 1) {
      const home = [...homes][0]
      groups.set(home, [...(groups.get(home) ?? []), ...members])
    } else {
      for (const index of members) shared.add(index)
    }
    groups.delete(root)
  }
  const flows: Flow[] = [...groups.values()]
    .map((members): Flow => ({ entry: entryOf(members, calls, opening), steps: members }))
    .flatMap((flow) => (flow.steps.length > LONG_FLOW ? partsOf(flow, calls, callable, owner, opening) : [flow]))

  // Los tests, con el flujo (o la parte) al que llaman.
  for (const test of steps.filter((step) => step.role === 'test')) {
    for (const flow of flows) {
      if (calls(test.index).some((called) => flow.steps.includes(called))) flow.steps.push(test.index)
    }
  }
  for (const flow of flows) flow.steps.sort((a, b) => a - b)
  return { flows: flows.sort((a, b) => (a.of ?? a.entry) - (b.of ?? b.entry) || a.entry - b.entry), shared: [...shared].sort((a, b) => a - b) }
}

/**
 * Las llamadas de cada paso, contando `new C()` también como llamada al
 * constructor de C: el análisis la apunta a la clase, y sin esto los
 * constructores parecerían sueltos.
 */
export function callsOf(steps: ReviewStep[]): (index: number) => number[] {
  const constructors = new Map<string, number>()
  for (const step of steps) {
    const owner = constructorOf(step.symbol)
    if (owner !== null) constructors.set(`${step.path}#${owner}`, step.index)
  }
  const cache = new Map<number, number[]>()
  return (index) => {
    const known = cache.get(index)
    if (known) return known
    const direct = steps[index]?.calls ?? []
    const built = direct.flatMap((called) => {
      const target = steps[called]
      const ctor = target ? constructors.get(`${target.path}#${target.symbol}`) : undefined
      return ctor !== undefined && ctor !== index ? [called, ctor] : [called]
    })
    const all = [...new Set(built)]
    cache.set(index, all)
    return all
  }
}

/** La entrada: una función o un método al que nadie del grupo llama; entre varios, el que llega a más pasos. */
function entryOf(members: number[], calls: (index: number) => number[], callable: (index: number) => boolean): number {
  const inside = new Set(members)
  const called = new Set(members.flatMap((index) => calls(index).filter((other) => inside.has(other))))
  const reach = (start: number) => reachable([start], inside, calls).size
  const roots = members.filter((index) => !called.has(index))
  const candidates = roots.some(callable) ? roots.filter(callable) : roots.length > 0 ? roots : members
  return candidates.reduce((best, index) => (reach(index) > reach(best) ? index : best))
}

function reachable(from: number[], inside: Set<number>, calls: (index: number) => number[]): Set<number> {
  const seen = new Set(from)
  const queue = [...from]
  while (queue.length > 0) {
    const current = queue.pop() as number
    for (const next of calls(current)) {
      if (inside.has(next) && !seen.has(next)) {
        seen.add(next)
        queue.push(next)
      }
    }
  }
  return seen
}

/**
 * Un flujo largo, por partes. Primero por sus entradas (`main`, el bucle, un
 * evento de teclado…): cada paso va con la más cercana. Si eso no lo reparte (una
 * entrada lo alcanza casi todo), por lo que llama la entrada, el siguiente nivel.
 * Si aun así una parte se lo lleva casi todo, se mira un nivel más abajo de ella.
 */
function partsOf(
  flow: Flow,
  calls: (index: number) => number[],
  callable: (index: number) => boolean,
  owner: (index: number) => string,
  opening: (index: number) => boolean,
  depth = 0,
): Flow[] {
  const inside = new Set(flow.steps)
  const called = new Set(flow.steps.flatMap((index) => calls(index).filter((other) => inside.has(other))))
  const roots = flow.steps.filter((index) => opening(index) && !called.has(index))
  // Lo que llama la entrada; si solo llama a una cosa, el nivel que interesa es el de debajo.
  const level = () => {
    let below = calls(flow.entry).filter((index) => inside.has(index) && callable(index))
    while (below.length === 1) below = calls(below[0]).filter((index) => inside.has(index) && callable(index) && index !== flow.entry)
    return [...new Set(below)].sort((a, b) => a - b)
  }
  const attempts = [roots, level()].filter((starts) => starts.length >= 2)
  let dominant: Flow | null = null
  for (const starts of attempts) {
    const split = assign(flow, starts, calls, owner)
    const big = split.filter((part) => part.steps.length >= SMALL_PART)
    if (big.length >= 2) {
      // Una parte diminuta no compensa: va con la parte de su mismo fichero o, si no hay, con la más grande.
      const file = (index: number) => owner(index).split('#')[0]
      for (const part of split.filter((other) => other.steps.length < SMALL_PART)) {
        const files = new Set(part.steps.map(file))
        const target = big.find((other) => other.steps.some((index) => files.has(file(index)))) ?? big.reduce((a, b) => (b.steps.length > a.steps.length ? b : a))
        target.steps.push(...part.steps)
      }
      return big.flatMap((part) => {
        const piece = { entry: part.entry, steps: [...part.steps].sort((a, b) => a - b), of: flow.entry }
        if (piece.steps.length <= LONG_FLOW || depth >= MAX_DEPTH) return [piece]
        return partsOf({ entry: piece.entry, steps: piece.steps }, calls, callable, owner, opening, depth + 1).map((deeper) => ({ ...deeper, of: flow.entry }))
      })
    }
    dominant ??= split.reduce((a, b) => (b.steps.length > a.steps.length ? b : a))
  }
  // Una sola parte se lo lleva casi todo: se reparte desde su entrada, un nivel más abajo.
  if (dominant && dominant.entry !== flow.entry && depth < MAX_DEPTH) {
    return partsOf({ entry: dominant.entry, steps: flow.steps }, calls, callable, owner, opening, depth + 1).map((piece) => ({ ...piece, of: flow.entry }))
  }
  return [flow]
}

/** Cada paso, con la entrada más cercana (búsqueda en anchura desde todas a la vez); lo que ninguna alcanza, con su clase o con quien lo usa. */
function assign(flow: Flow, starts: number[], calls: (index: number) => number[], owner: (index: number) => string): Flow[] {
  const inside = new Set(flow.steps)
  const home = new Map<number, number>(starts.map((start) => [start, start]))
  let frontier = [...starts]
  while (frontier.length > 0) {
    const next: number[] = []
    for (const current of frontier) {
      for (const other of calls(current)) {
        if (inside.has(other) && !home.has(other)) {
          home.set(other, home.get(current) as number)
          next.push(other)
        }
      }
    }
    frontier = next
  }
  const byClass = new Map<string, number>()
  for (const index of flow.steps) if (home.has(index)) byClass.set(owner(index), home.get(index) as number)
  for (const index of flow.steps) {
    if (home.has(index)) continue
    const user = flow.steps.find((other) => home.has(other) && calls(other).includes(index))
    home.set(index, byClass.get(owner(index)) ?? (user !== undefined ? (home.get(user) as number) : starts[0]))
  }
  return starts.map((start) => ({ entry: start, steps: flow.steps.filter((index) => home.get(index) === start) }))
}
