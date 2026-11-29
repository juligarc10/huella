import { GitFork } from 'lucide-react'

import { classColor, classOf } from '@/components/review/class-mark'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { ReviewResult, ReviewStep } from '@/lib/api'
import type { Flow } from '@/lib/flows'

/** Un carril: un flujo con nombre, o los cambios sueltos. */
export interface Lane {
  name: string
  entry: ReviewStep | null
  steps: number[]
}

/** Los carriles de una revisión: los flujos de dos o más pasos y, aparte, lo suelto. */
export function lanesOf(review: ReviewResult, flows: Flow[]): Lane[] {
  const code = (flow: Flow) => flow.steps.filter((index) => review.steps[index]?.role === 'flow').length
  const real = flows.filter((flow) => code(flow) >= 2)
  const loose = flows.filter((flow) => code(flow) < 2).flatMap((flow) => flow.steps)
  const lanes: Lane[] = real.map((flow) => {
    const entry = review.steps[flow.entry] ?? null
    return { name: entry?.symbol ?? entry?.display_path ?? 'Flujo', entry, steps: flow.steps }
  })
  if (loose.length > 0) lanes.push({ name: 'Cambios sueltos', entry: null, steps: [...new Set(loose)].sort((a, b) => a - b) })
  return lanes
}

/** Hay carriles que enseñar si hay al menos dos flujos de verdad: uno solo es la tarea entera. */
export function hasLanes(lanes: Lane[]): boolean {
  return lanes.filter((lane) => lane.entry).length >= 2
}

const ALL = 'todos'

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
        <SelectItem value={ALL}>Todos los flujos · {review.steps.length} pasos</SelectItem>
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
  const flows = lanes.filter((lane) => lane.entry).length
  if (!hasLanes(lanes)) return null
  return (
    <section className="flex flex-col gap-3" aria-label="Flujos independientes">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <GitFork className="size-4 text-brand" aria-hidden="true" /> Esta tarea tiene {flows} flujos independientes
      </h3>
      <p className="max-w-prose text-sm text-muted-foreground">
        Cada uno empieza en su propia entrada y no llama a los demás. Revísalos de uno en uno: se entienden mejor por separado.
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
                {active === index ? 'Viendo este' : 'Revisar este flujo'}
              </Button>
            </li>
          )
        })}
      </ol>
    </section>
  )
}
