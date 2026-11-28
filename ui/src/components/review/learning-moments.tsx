import { CheckCircle2, FlaskConical, Lightbulb, ListOrdered, RotateCcw, Table2, XCircle } from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'

import { Button } from '@/components/ui/button'
import type { StoredWalkthrough, Storyline } from '@/lib/api'

type Walk = StoredWalkthrough['walkthrough']
import { useRecordCheck } from '@/lib/queries'
import { cn } from '@/lib/utils'

/**
 * Las piezas de aprendizaje del recorrido (PRIMM: predecir, ejecutar, investigar,
 * modificar), hechas para leer código ajeno:
 * - los tests como ejemplos, antes de la implementación;
 * - predecir antes de ver una parada;
 * - la traza del caso, parada a parada;
 * - ordenar el flujo (un ejercicio de Parsons) para comprobar que se entiende.
 */

/** Términos que se repasan al empezar una revisión. */
const REVIEWED_TERMS = 3

/**
 * Repaso al empezar (repetición espaciada): los términos que costaron en tareas
 * anteriores vuelven unos días después, cuando recordarlos todavía cuesta un
 * poco y por eso se fijan. Saberlo o no cuenta para la próxima vez.
 */
export function SpacedReview({ session, terms }: { session: string; terms: { term: string; meaning: string; known: number; missed: number }[] }) {
  const record = useRecordCheck(session)
  const [shown, setShown] = useState<Set<string>>(new Set())
  const [answered, setAnswered] = useState<Set<string>>(new Set())
  const shaky = terms.filter((term) => term.missed > term.known).slice(0, REVIEWED_TERMS)
  if (shaky.length === 0) return null
  const answer = (term: (typeof shaky)[number], verdict: 'yes' | 'no') => {
    record.mutate({ question: `Repaso: ${term.term}`, verdict, terms: [{ term: term.term, meaning: term.meaning }] })
    setAnswered(new Set([...answered, term.term]))
  }
  return (
    <section className="flex flex-col gap-2 rounded-2xl border bg-card px-5 py-4" aria-label="Repaso">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <RotateCcw className="size-4 text-brand" aria-hidden="true" /> Repaso de tareas anteriores
      </h3>
      <p className="text-sm text-muted-foreground">Te costaron la última vez. Intenta recordarlos antes de mirar.</p>
      <ul className="flex flex-col gap-2">
        {shaky.map((term) => (
          <li key={term.term} className="flex flex-wrap items-center gap-2 text-sm">
            <span>
              ¿Qué es <strong>{term.term}</strong>?
            </span>
            {shown.has(term.term) ? (
              <>
                <span className="answer-enter text-muted-foreground">{term.meaning}</span>
                {!answered.has(term.term) && (
                  <span className="flex gap-1">
                    <Button size="sm" variant="outline" className="h-7" onClick={() => answer(term, 'yes')}>
                      Lo sabía
                    </Button>
                    <Button size="sm" variant="ghost" className="h-7" onClick={() => answer(term, 'no')}>
                      Aún no
                    </Button>
                  </span>
                )}
              </>
            ) : (
              <Button size="sm" variant="ghost" className="h-7" onClick={() => setShown(new Set([...shown, term.term]))}>
                Ver
              </Button>
            )}
          </li>
        ))}
      </ul>
    </section>
  )
}

/** Los tests como ejemplos (dado, cuando, entonces): qué debe pasar, antes de ver cómo. */
export function TestExamples({ story, stepLink }: { story: Storyline; stepLink: (step: number) => ReactNode }) {
  if (story.examples.length === 0) return null
  return (
    <section className="flex flex-col gap-3" aria-label="Lo que debe pasar, según los tests">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <FlaskConical className="size-4 text-brand" aria-hidden="true" /> Lo que debe pasar, según los tests
      </h3>
      <p className="max-w-prose text-sm text-muted-foreground">
        Léelos antes que el código: sabiendo qué debe pasar, lo que veas después es la manera de conseguirlo.
      </p>
      <div className="grid gap-2 md:grid-cols-2">
        {story.examples.map((example) => (
          <article key={example.title} className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3">
            <h4 className="font-semibold">{example.title}</h4>
            <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm">
              <dt className="font-semibold text-muted-foreground">Dado</dt>
              <dd>{example.given}</dd>
              <dt className="font-semibold text-muted-foreground">Cuando</dt>
              <dd>{example.when}</dd>
              <dt className="font-semibold text-brand">Entonces</dt>
              <dd className="font-medium">{example.then}</dd>
            </dl>
            {example.step !== null && <div className="text-xs text-muted-foreground">Lo comprueba {stepLink(example.step)}</div>}
          </article>
        ))}
      </div>
    </section>
  )
}

/**
 * Antes de ver la parada: una pregunta para pensar con los datos del caso. Primero
 * se responde (aunque sea de cabeza) y luego se compara: lo que se predice y se
 * contrasta se recuerda mucho mejor que lo que solo se lee.
 */
export function PredictCard({ question, answer }: { question: string; answer: string }) {
  const [shown, setShown] = useState(false)
  return (
    <section className="flex flex-col gap-2 rounded-xl border border-dashed border-brand bg-brand-soft/30 px-4 py-3" aria-label="Antes de seguir">
      <p className="flex gap-2 text-[15px] leading-relaxed">
        <Lightbulb className="mt-1 size-4 shrink-0 text-brand" aria-hidden="true" />
        <span>
          <span className="font-semibold">Antes de seguir: </span>
          {question}
        </span>
      </p>
      {shown ? (
        <p className="answer-enter rounded-lg bg-card px-3 py-2 text-sm leading-relaxed">{answer}</p>
      ) : (
        <Button size="sm" variant="outline" className="self-start" onClick={() => setShown(true)}>
          Ya lo he pensado: ver la respuesta
        </Button>
      )}
    </section>
  )
}

/**
 * La traza del caso: los valores que van tomando las líneas clave, parada a
 * parada, hasta donde se ha llegado. Es la «máquina» que hay que tener en la
 * cabeza para seguir el código, puesta a la vista.
 */
export function TraceTable({ walk, position, name }: { walk: Walk; position: number; name: (stop: number) => string }) {
  const rows = walk.stops
    .slice(0, position + 1)
    .flatMap((stop, index) => stop.values.map((value) => ({ stop: index, quote: value.quote, value: value.value })))
  if (rows.length === 0) return null
  return (
    <details className="rounded-xl border bg-card px-4 py-2 text-sm" open={false}>
      <summary className="flex cursor-pointer items-center gap-2 py-1 font-semibold">
        <Table2 className="size-4 text-brand" aria-hidden="true" /> La traza del caso hasta aquí
        <span className="font-normal text-muted-foreground">({rows.length} valores)</span>
      </summary>
      <div className="overflow-x-auto pb-2">
        <table className="w-full text-xs">
          <thead className="text-left text-muted-foreground">
            <tr>
              <th className="py-1 pr-3 font-medium">Parada</th>
              <th className="py-1 pr-3 font-medium">Línea</th>
              <th className="py-1 font-medium">Vale</th>
            </tr>
          </thead>
          <tbody className="divide-y">
            {rows.map((row, index) => (
              <tr key={index} className={cn(row.stop === position && 'bg-brand-soft/40')}>
                <td className="py-1 pr-3 whitespace-nowrap">
                  {row.stop + 1}. {name(row.stop)}
                </td>
                <td className="max-w-80 truncate py-1 pr-3 font-mono" title={row.quote}>
                  {row.quote.trim()}
                </td>
                <td className="py-1">{row.value}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </details>
  )
}

/** Barajado estable: el mismo orden cada vez que se abre, pero no el correcto. */
function shuffled<T>(items: T[]): T[] {
  const order = items.map((item, index) => ({ item, key: (index * 7919 + 13) % 101 }))
  const result = order.sort((a, b) => a.key - b.key).map((entry) => entry.item)
  return result.every((item, index) => item === items[index]) && items.length > 1 ? [...items.slice(1), items[0]] : result
}

/**
 * Ordenar el flujo (un ejercicio de Parsons): las paradas del recorrido,
 * desordenadas; se pulsan en el orden en que se ejecutan. Comprueba que se
 * entiende cómo encaja todo sin tener que escribir nada.
 */
export function OrderTheFlow({ walk, name }: { walk: Walk; name: (stop: number) => string }) {
  const stops = useMemo(() => walk.stops.map((_, index) => index).slice(0, 7), [walk])
  const options = useMemo(() => shuffled(stops), [stops])
  const [picked, setPicked] = useState<number[]>([])
  if (stops.length < 3) return null
  const done = picked.length === stops.length
  const right = done && picked.every((stop, index) => stop === stops[index])
  return (
    <section className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3" aria-label="Ordena el flujo">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <ListOrdered className="size-4 text-brand" aria-hidden="true" /> Ordena el flujo
      </h3>
      <p className="text-sm text-muted-foreground">Pulsa las paradas en el orden en que se ejecutan.</p>
      <div className="flex flex-wrap gap-2">
        {options.map((stop) => {
          const at = picked.indexOf(stop)
          return (
            <Button
              key={stop}
              size="sm"
              variant={at >= 0 ? 'default' : 'outline'}
              disabled={at >= 0 || done}
              onClick={() => setPicked([...picked, stop])}
            >
              {at >= 0 && <span className="tabular-nums">{at + 1}.</span>} {name(stop)}
            </Button>
          )
        })}
      </div>
      {done && (
        <div className={cn('flex flex-col gap-1 rounded-lg px-3 py-2 text-sm', right ? 'bg-brand-soft' : 'bg-warn-soft')}>
          <p className="flex items-center gap-2 font-medium">
            {right ? <CheckCircle2 className="size-4 text-brand" aria-hidden="true" /> : <XCircle className="size-4 text-warn" aria-hidden="true" />}
            {right ? 'Ese es el orden en que se ejecuta.' : 'No es el orden en que se ejecuta:'}
          </p>
          {!right && (
            <ol className="list-decimal pl-5">
              {stops.map((stop) => (
                <li key={stop} className={cn(picked[stops.indexOf(stop)] !== stop && 'font-semibold')}>
                  {name(stop)}
                </li>
              ))}
            </ol>
          )}
        </div>
      )}
      {picked.length > 0 && (
        <Button size="sm" variant="ghost" className="self-start" onClick={() => setPicked([])}>
          <RotateCcw aria-hidden="true" /> Empezar de nuevo
        </Button>
      )}
    </section>
  )
}
