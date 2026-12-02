import type { ReviewStep, Storyline } from './api'
import { callsOf } from './flows'

/**
 * Qué une en el código dos capítulos del mapa. La flecha la dibuja el guion del
 * agente; esto busca en las llamadas entre pasos lo que la sostiene, para que no
 * dependa solo de lo que diga su etiqueta.
 */
export interface ChapterLink {
  /** Llamadas directas de un paso de un capítulo a uno del otro: [quien llama, a quien llama]. */
  calls: [number, number][]
  /** Sin llamadas directas: el camino más corto de llamadas, del primer capítulo al segundo, pasando por otros pasos. */
  path: number[] | null
  /** Las llamadas van al revés: el segundo capítulo llama al primero (un callback, un oyente que se registra). */
  reverse: boolean
}

/** Más largo que esto, el camino ya no explica la flecha: pasa por media tarea. */
const MAX_PATH = 5

const none: ChapterLink = { calls: [], path: null, reverse: false }

/**
 * Lo que une los capítulos `from` y `to`, en este orden:
 * 1. llamadas directas de uno al otro;
 * 2. un camino que solo pasa por pasos del capítulo de origen (`play` → `narration` → `narrate`);
 * 3. llamadas al revés (quien usa una configuración la llama, no al contrario);
 * 4. un camino por pasos de otros capítulos, lo menos fiable: una llamada resuelta
 *    por el nombre puede unir cosas que no se tocan.
 *
 * Las llamadas van ordenadas por lo que mejor explica la flecha: primero las que
 * nombra su etiqueta («llama a Simulation.step»), luego entre métodos y funciones,
 * y al final las que van a constantes y tipos.
 */
export function linkOf(steps: ReviewStep[], story: Storyline, from: number, to: number, label = '', calls = callsOf(steps)): ChapterLink {
  const stepsOf = (chapter: number) => story.chapters[chapter]?.steps ?? []
  const said = label.toLowerCase()
  const callable = (index: number) => ['method', 'function'].includes(String(steps[index]?.kind).toLowerCase())
  const named = (index: number) => {
    const symbol = steps[index]?.symbol?.toLowerCase()
    return Boolean(symbol) && (said.includes(symbol as string) || said.includes((symbol as string).split('.').pop() as string))
  }
  // `LlmNarrator` «llama» a la interfaz `Narrator`, y `LlmNarrator.narrate` a `Narrator.narrate`:
  // es que la implementa, no una llamada.
  const interfaces = new Set(steps.filter((step) => String(step.kind).toLowerCase() === 'interface').map((step) => step.symbol))
  const member = (index: number) => steps[index]?.symbol?.split('.') ?? []
  const implementing = (caller: number, called: number) => {
    const [a, b] = [member(caller), member(called)]
    if (interfaces.has(steps[called]?.symbol) && ['class', 'interface'].includes(String(steps[caller]?.kind).toLowerCase())) return true
    return a.length > 1 && b.length > 1 && a[a.length - 1] === b[b.length - 1] && interfaces.has(b.slice(0, -1).join('.'))
  }
  const real = (caller: number) => calls(caller).filter((called) => called !== caller && !implementing(caller, called))
  const score = ([caller, called]: [number, number]) => (named(called) ? 4 : 0) + (named(caller) ? 2 : 0) + (callable(called) ? 2 : 0) + (callable(caller) ? 1 : 0)
  const direct = (a: number, b: number) => {
    const target = new Set(stepsOf(b))
    const found = stepsOf(a).flatMap((step) => real(step).filter((called) => target.has(called)).map((called): [number, number] => [step, called]))
    return found.sort((x, y) => score(y) - score(x))
  }
  const forward = direct(from, to)
  if (forward.length > 0) return { calls: forward, path: null, reverse: false }
  const origin = new Set(stepsOf(from))
  const targets = new Set(stepsOf(to))
  const inside = shortestPath(stepsOf(from), targets, real, (index) => origin.has(index))
  if (inside) return { calls: [], path: inside, reverse: false }
  const back = direct(to, from)
  if (back.length > 0) return { calls: back, path: null, reverse: true }
  const path = shortestPath(stepsOf(from), targets, real, () => true)
  if (path) return { calls: [], path, reverse: false }
  return none
}

/** Búsqueda en anchura desde todos los pasos de un capítulo a la vez, hasta el primero que es del otro; solo pasa por los pasos que `through` deja. */
function shortestPath(starts: number[], targets: Set<number>, calls: (index: number) => number[], through: (index: number) => boolean): number[] | null {
  const previous = new Map<number, number | null>(starts.map((start) => [start, null]))
  let frontier = [...starts]
  for (let depth = 1; depth < MAX_PATH && frontier.length > 0; depth++) {
    const next: number[] = []
    for (const current of frontier) {
      for (const called of calls(current)) {
        if (previous.has(called)) continue
        previous.set(called, current)
        if (targets.has(called)) {
          const path = [called]
          for (let at = previous.get(called); at !== null && at !== undefined; at = previous.get(at)) path.unshift(at)
          return path
        }
        if (through(called)) next.push(called)
      }
    }
    frontier = next
  }
  return null
}

/** La llamada que mejor resume la flecha, para escribirla en el mapa: «A.m → B.n», con cuántas más hay. */
export function linkSummary(steps: ReviewStep[], link: ChapterLink, name: (step: ReviewStep) => string): string {
  const named = (index: number) => (steps[index] ? name(steps[index]) : '?')
  if (link.calls.length > 0) {
    const [caller, called] = link.calls[0]
    const more = link.calls.length > 1 ? ` (+${link.calls.length - 1})` : ''
    return link.reverse ? `${named(called)} ← ${named(caller)}${more}` : `${named(caller)} → ${named(called)}${more}`
  }
  if (link.path) return link.path.map(named).join(' → ')
  return ''
}
