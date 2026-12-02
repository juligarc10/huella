import { GitFork } from 'lucide-react'

import { classColor, classOf } from '@/components/review/class-mark'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { ReviewResult, ReviewStep } from '@/lib/api'
import type { Flow, Flows } from '@/lib/flows'

/**
 * Un carril: un flujo con nombre, una parte de un flujo largo, el código común
 * (lo que usan muchos) o los cambios sueltos.
 */
export interface Lane {
  name: string
  kind: 'flow' | 'part' | 'shared' | 'loose'
  entry: ReviewStep | null
  steps: number[]
  /** En una parte: el nombre del flujo largo del que es parte. */
  of?: string
}

/** Los carriles de una revisión: los flujos (o sus partes) de dos o más pasos y, aparte, lo común y lo suelto. */
export function lanesOf(review: ReviewResult, { flows, shared }: Flows): Lane[] {
  const code = (flow: Flow) => flow.steps.filter((index) => review.steps[index]?.role === 'flow').length
  const nameOf = (index: number) => review.steps[index]?.symbol ?? review.steps[index]?.display_path ?? 'Flujo'
  const real = flows.filter((flow) => code(flow) >= 2)
  const loose = flows.filter((flow) => code(flow) < 2).flatMap((flow) => flow.steps)
  const lanes: Lane[] = real.map((flow) => ({
    name: nameOf(flow.entry),
    kind: flow.of === undefined ? 'flow' : 'part',
    entry: review.steps[flow.entry] ?? null,
    steps: flow.steps,
    of: flow.of === undefined ? undefined : nameOf(flow.of),
  }))
  if (shared.length > 0) lanes.push({ name: 'Código común', kind: 'shared', entry: null, steps: shared })
  if (loose.length > 0) lanes.push({ name: 'Cambios sueltos', kind: 'loose', entry: null, steps: [...new Set(loose)].sort((a, b) => a - b) })
  return lanes
}

/** Hay carriles que enseñar si hay al menos dos flujos o partes: uno solo es la tarea entera. */
export function hasLanes(lanes: Lane[]): boolean {
  return lanes.filter((lane) => lane.entry).length >= 2
}

/** Cuántos flujos independientes hay: los flujos enteros más los largos que salen por partes. */
function independent(lanes: Lane[]): number {
  return lanes.filter((lane) => lane.kind === 'flow').length + new Set(lanes.filter((lane) => lane.kind === 'part').map((lane) => lane.of)).size
}

const ALL = 'todos'

/** Lo que dice el botón de cada carril, según lo que es. */
const pickLabel: Record<Lane['kind'], string> = {
  flow: 'Revisar este flujo',
  part: 'Revisar esta parte',
  shared: 'Revisar estos pasos',
  loose: 'Revisar estos pasos',
}

/** Cómo se nombra en la barra de la presentación lo que se está revisando. */
export function laneLabel(lane: Lane): string {
  if (lane.kind === 'part') return 'Revisando solo la parte'
  if (lane.kind === 'flow') return 'Revisando solo el flujo'
  return 'Revisando solo'
}

/**
 * Mientras se revisa, cambiar de flujo sin volver a la portada ni a «Orientar»:
 * cada opción dice cuántos pasos lleva revisados, para saber cuál queda.
 */
export function FlowPicker({
  review,
  lanes,
  active,
  onPick,
}: {
  review: ReviewResult
  lanes: Lane[]
  active: number | null
  onPick: (lane: number | null) => void
}) {
  if (!hasLanes(lanes)) return null
  const progress = (lane: Lane) => {
    const steps = lane.steps.map((step) => review.steps[step]).filter(Boolean)
    return `${steps.filter((step) => step?.verdict).length}/${steps.length}`
  }
  return (
    <Select value={active === null ? ALL : String(active)} onValueChange={(value) => onPick(value === ALL ? null : Number(value))}>
      <SelectTrigger size="sm" className="h-7 max-w-full gap-1 bg-card text-xs" aria-label="Flujo que se revisa">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={ALL}>Todo · {review.steps.length} pasos</SelectItem>
        {lanes.map((lane, index) => (
          <SelectItem key={lane.name + index} value={String(index)}>
            <span className={lane.entry ? 'font-mono' : undefined}>{lane.name}</span>
            <span className="text-muted-foreground tabular-nums">· {progress(lane)} revisados</span>
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

/**
 * En la portada, si la tarea tiene varios flujos que no se tocan: un carril por
 * flujo, con su entrada, sus clases y su progreso. Revisar uno limita la
 * presentación a sus pasos, para leerlo entero sin mezclarlo con los demás.
 */
export function FlowLanes({
  review,
  lanes,
  active,
  onPick,
}: {
  review: ReviewResult
  lanes: Lane[]
  active: number | null
  onPick: (lane: number | null) => void
}) {
  if (!hasLanes(lanes)) return null
  const flows = independent(lanes)
  const long = lanes.find((lane) => lane.kind === 'part')?.of
  const parts = lanes.filter((lane) => lane.kind === 'part').length
  // Un solo flujo, largo: no hay flujos independientes, sino partes de uno.
  const single = flows === 1 && long !== undefined
  return (
    <section className="flex flex-col gap-3" aria-label={single ? 'Partes del flujo' : 'Flujos independientes'}>
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <GitFork className="size-4 text-brand" aria-hidden="true" />
        {single ? `Esta tarea es un solo flujo largo: revísalo en ${parts} partes` : `Esta tarea tiene ${flows} flujos independientes`}
      </h3>
      <p className="max-w-prose text-sm text-muted-foreground">
        {single ? (
          <>
            Todo cuelga de <span className="font-mono">{long}</span>, pero es demasiado para leerlo de una vez. Cada parte empieza en una
            entrada propia (un evento, el bucle, el arranque…) o en una de las piezas que llama.
          </>
        ) : (
          <>
            Cada uno empieza en su propia entrada y no llama a los demás. Revísalos de uno en uno: se entienden mejor por separado.
            {parts > 0 && ' Los más largos van por partes.'}
          </>
        )}
        {lanes.some((lane) => lane.kind === 'shared') && ' Lo que usan muchos (utilidades, tipos comunes) va aparte, en «Código común».'}
      </p>
      <ol className="flex flex-col gap-2">
        {lanes.map((lane, index) => {
          const steps = lane.steps.map((step) => review.steps[step]).filter((step): step is ReviewStep => Boolean(step))
          const done = steps.filter((step) => step.verdict).length
          const classes = [...new Set(steps.filter((step) => step.role === 'flow').map(classOf))]
          return (
            <li
              key={lane.name + index}
              className="flex flex-wrap items-center gap-3 rounded-xl border bg-card px-4 py-3"
              style={lane.entry ? { boxShadow: `inset 4px 0 0 ${classColor(classOf(lane.entry))}` } : undefined}
            >
              <div className="flex min-w-0 flex-1 flex-col gap-1">
                <span className="truncate font-mono text-sm font-semibold">{lane.name}</span>
                <span className="flex flex-wrap items-center gap-1 text-xs text-muted-foreground">
                  {lane.kind === 'part' && !single && <span>parte de <span className="font-mono">{lane.of}</span> ·</span>}
                  {steps.length} pasos · {done} revisados
                  {classes.slice(0, 5).map((name) => (
                    <span key={name} className="rounded px-1 font-mono" style={{ backgroundColor: classColor(name, 0.14) }}>
                      {name}
                    </span>
                  ))}
                  {classes.length > 5 && <span>y {classes.length - 5} más</span>}
                </span>
              </div>
              <div className="h-1.5 w-24 overflow-hidden rounded-full bg-muted" aria-hidden="true">
                <div className="h-full rounded-full bg-brand" style={{ width: `${steps.length ? (done / steps.length) * 100 : 0}%` }} />
              </div>
              <Button size="sm" variant={active === index ? 'default' : 'outline'} onClick={() => onPick(active === index ? null : index)}>
                {active === index ? 'Viendo esto' : pickLabel[lane.kind]}
              </Button>
            </li>
          )
        })}
      </ol>
    </section>
  )
}
