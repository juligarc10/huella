import type { ReviewStep } from '@/lib/api'
import { cn } from '@/lib/utils'

/**
 * Un color por clase, para saber de un vistazo de qué clase es un paso aunque
 * esté partido en varios (la clase y cada método son pasos aparte). Sale de un
 * hash del nombre: es el mismo en cada revisión y en cada vista. OKLCH con la
 * luminosidad fija para que se lea igual en tema claro y oscuro.
 */

/** La clase (o el fichero, si no hay clase) a la que pertenece un paso. */
export function classOf(step: ReviewStep): string {
  if (step.symbol) return step.symbol.split(/[.#:]/)[0] || step.symbol
  const file = step.path.split('/').pop() ?? step.path
  return file.replace(/\.[^.]+$/, '')
}

function hue(name: string) {
  let hash = 0
  for (const char of name) hash = (hash * 31 + char.charCodeAt(0)) | 0
  // Saltos de ~137,5° (ángulo áureo): nombres parecidos no salen de colores parecidos.
  return Math.abs(hash * 137.508) % 360
}

export function classColor(name: string, alpha = 1) {
  return `oklch(0.64 0.14 ${hue(name).toFixed(1)} / ${alpha})`
}

/** El método dentro de la clase: `look` de `RulesEngine.look`. */
const member = (step: ReviewStep) => {
  if (!step.symbol) return null
  const parts = step.symbol.split(/[.#:]/).filter(Boolean)
  return parts.length > 1 ? parts.slice(1).join('.') : null
}

/**
 * «RulesEngine › look · 2 de 5»: la clase con su color, el miembro y cuántos
 * pasos de esa clase hay en la revisión. Con eso, un paso partido no pierde el foco.
 */
export function ClassMark({ step, steps, className }: { step: ReviewStep; steps: ReviewStep[]; className?: string }) {
  const name = classOf(step)
  const same = steps.filter((other) => other.path === step.path && classOf(other) === name)
  const at = same.findIndex((other) => other.index === step.index) + 1
  const inner = member(step)
  return (
    <span
      className={cn('inline-flex max-w-full items-center gap-1.5 rounded-md px-1.5 py-0.5 font-mono text-xs', className)}
      style={{ backgroundColor: classColor(name, 0.14), boxShadow: `inset 3px 0 0 ${classColor(name)}` }}
      title={same.length > 1 ? `${same.length} pasos de ${name} en esta revisión` : undefined}
    >
      <span className="truncate font-semibold">{name}</span>
      {inner && (
        <>
          <span aria-hidden="true" className="text-muted-foreground">
            ›
          </span>
          <span className="truncate">{inner}</span>
        </>
      )}
      {same.length > 1 && (
        <span className="shrink-0 font-sans text-muted-foreground tabular-nums">
          · {at} de {same.length}
        </span>
      )}
      {step.known && (
        // Ya la revisaste: las ayudas sobran, lo que importa es lo nuevo.
        <span
          className="shrink-0 rounded-sm bg-brand/15 px-1 font-sans text-[11px] text-accent-foreground"
          title={`La revisaste en ${step.known.reviews} ${step.known.reviews === 1 ? 'tarea' : 'tareas'} (la última, ${step.known.last.slice(0, 10)}): céntrate en lo que cambia ahora.`}
        >
          ya la conoces
        </span>
      )}
    </span>
  )
}
