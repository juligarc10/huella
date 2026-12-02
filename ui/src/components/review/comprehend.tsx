import { ArrowLeft, ArrowRight, Compass, FlaskConical, ListChecks, MessageSquareText, Route, Search } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'

import { ClassMark } from '@/components/review/class-mark'
import { FlowLanes, lanesOf } from '@/components/review/flow-lanes'
import { BreaksQuiz, Checks } from '@/components/review/idea-parts'
import { OrderTheFlow, PredictCard, SpacedReview, TestExamples } from '@/components/review/learning-moments'
import { ProblemToSolution } from '@/components/review/problem'
import { RecordCoverage } from '@/components/review/record-coverage'
import { Objectives, TaskKindChip, TaskTemplate } from '@/components/review/task-template'
import { TeachBackPanel } from '@/components/review/teach-back'
import { Button } from '@/components/ui/button'
import type { ReviewResult } from '@/lib/api'
import { flowsOf } from '@/lib/flows'
import { useReviewTime } from '@/lib/queries'
import { cn } from '@/lib/utils'

/**
 * «Comprender»: la revisión como una sesión de comprensión en seis momentos
 * (PRIMM: predecir, ejecutar, investigar, modificar), en lugar de vistas
 * paralelas entre las que repartir la atención:
 *
 * 1. Orientar: de qué va, qué tipo de tarea es, qué vas a aprender, los flujos.
 * 2. Predecir: qué debe pasar según los tests, y qué esperas del recorrido.
 * 3. Recorrer: el caso seguido por el código en orden de ejecución.
 * 4. Investigar: el detalle, idea a idea, con su código.
 * 5. Comprobar: ordenar el flujo, qué se rompería, las preguntas.
 * 6. Explicar y decidir: con tus palabras, tus dudas, el veredicto.
 *
 * Reutiliza las piezas de siempre: el recorrido y la presentación llegan hechos.
 */

const MOMENTS = [
  { id: 'orient', label: 'Orientar', icon: Compass },
  { id: 'predict', label: 'Predecir', icon: FlaskConical },
  { id: 'walk', label: 'Recorrer', icon: Route },
  { id: 'investigate', label: 'Investigar', icon: Search },
  { id: 'check', label: 'Comprobar', icon: ListChecks },
  { id: 'explain', label: 'Explicar y decidir', icon: MessageSquareText },
] as const

type Moment = (typeof MOMENTS)[number]['id']

/**
 * Dónde se estaba, para volver ahí: «En Pasos» sale de «Comprender» y, al volver,
 * se sigue en el mismo momento y con el mismo flujo. Dura lo que la pestaña.
 */
function remembered(session: string): { moment: Moment; lane: number | null } {
  try {
    const saved = JSON.parse(sessionStorage.getItem(`huella:comprender:${session}`) ?? 'null') as { moment?: string; lane?: number | null } | null
    const moment = MOMENTS.find((item) => item.id === saved?.moment)?.id ?? 'orient'
    return { moment, lane: typeof saved?.lane === 'number' ? saved.lane : null }
  } catch {
    return { moment: 'orient', lane: null }
  }
}

function remember(session: string, moment: Moment, lane: number | null) {
  sessionStorage.setItem(`huella:comprender:${session}`, JSON.stringify({ moment, lane }))
}

/** Pinta una vista ajena (el recorrido) con los enlaces a pasos de «Comprender»: el manejador va como prop, no se llama al pintar. */
function WithStepLinks({ render, onStep }: { render: (onStep: (index: number) => void) => ReactNode; onStep: (index: number) => void }) {
  return render(onStep)
}

/** Cuánto llevas en cada momento: para ver dónde se va el tiempo y qué ayuda. */
function TimeSpent({ times }: { times: Record<string, number> }) {
  const shown = MOMENTS.filter((item) => (times[item.id] ?? 0) >= 30)
  if (shown.length === 0) return null
  const minutes = (seconds: number) => Math.max(1, Math.round(seconds / 60))
  return (
    <p className="text-xs text-muted-foreground">
      Tu tiempo en esta revisión:{' '}
      {shown.map((item) => `${item.label.toLowerCase()} ${minutes(times[item.id])} min`).join(' · ')}
    </p>
  )
}

export function Comprehend({
  review,
  session,
  walk,
  investigate,
  onStep,
}: {
  review: ReviewResult
  session: string
  /** El recorrido guiado; sus enlaces a un paso llevan a «Investigar». */
  walk: (onStep: (index: number) => void) => ReactNode
  /**
   * La presentación idea a idea, empezando por el flujo elegido (avisa si se cambia ahí)
   * y, si se llega desde un enlace a un paso, por la diapositiva de ese paso.
   */
  investigate: (lane: number | null, onLane: (lane: number | null) => void, step: number | null) => ReactNode
  /** Marca el paso como el actual de la revisión, sin cambiar de vista. */
  onStep: (index: number) => void
}) {
  const story = review.storyline
  const lanes = useMemo(() => lanesOf(review, flowsOf(review.steps)), [review])
  const [start] = useState(() => remembered(session))
  const [moment, setMoment] = useState<Moment>(start.moment)
  // El flujo recordado, solo si sigue existiendo: la tarea puede haber cambiado desde entonces.
  const [lane, setLane] = useState<number | null>(() => (start.lane !== null && lanes[start.lane] ? start.lane : null))
  // El paso por el que empieza «Investigar» cuando se llega desde un enlace a un paso.
  const [opened, setOpened] = useState<number | null>(null)
  useEffect(() => remember(session, moment, lane), [session, moment, lane])
  const position = MOMENTS.findIndex((item) => item.id === moment)
  // Medir en local cuánto se pasa en cada momento: dice qué ayuda de verdad.
  const { mutate: saveTime } = useReviewTime(session)
  const since = useRef(0)
  const spent = useRef<Moment>(start.moment)
  const flush = useCallback(() => {
    const seconds = Math.round((Date.now() - since.current) / 1000)
    if (since.current > 0 && seconds > 0) saveTime({ moment: spent.current, seconds })
    since.current = Date.now()
  }, [saveTime])
  // Se empieza a contar al abrir y, al salir de «Comprender», lo del momento actual también cuenta.
  useEffect(() => {
    since.current = Date.now()
    return () => flush()
  }, [flush])
  const go = (to: number, step: number | null = null) => {
    const next = MOMENTS[Math.min(Math.max(to, 0), MOMENTS.length - 1)]
    flush()
    spent.current = next.id
    setOpened(step)
    setMoment(next.id)
    window.scrollTo({ top: 0 })
  }
  const investigating = MOMENTS.findIndex((item) => item.id === 'investigate')
  // Un enlace a un paso no saca de «Comprender»: abre ese paso en «Investigar». Si el
  // flujo elegido no lo incluye, se quita, porque si no la presentación no lo tendría.
  const openStep = (index: number) => {
    if (lane !== null && !lanes[lane]?.steps.includes(index)) setLane(null)
    onStep(index)
    go(investigating, index)
  }
  // Elegir un flujo es ponerse a revisarlo: se salta a «Investigar» ya limitado a sus pasos.
  const reviewLane = (next: number | null) => {
    setLane(next)
    if (next !== null) go(investigating)
  }
  if (!story) return null
  const walkData = review.walkthrough?.walkthrough ?? null
  const stepLink = (index: number) => {
    const step = review.steps[index]
    if (!step) return null
    return (
      <button key={index} type="button" onClick={() => openStep(index)} title="Abrirlo en «Investigar»" className="rounded-md focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none">
        <ClassMark step={step} steps={review.steps} />
      </button>
    )
  }
  const ideas = story.chapters.filter((chapter) => chapter.kind !== 'test').flatMap((chapter) => chapter.ideas)
  const doubts = review.steps.filter((step) => step.understanding === 'doubt')
  const pending = review.steps.filter((step) => step.triage.level === 'must' && !step.verdict)

  return (
    <div className="flex flex-col gap-6">
      <nav aria-label="Momentos de la revisión" className="flex flex-wrap gap-1.5">
        {MOMENTS.map((item, index) => {
          const Icon = item.icon
          return (
            <Button
              key={item.id}
              variant={item.id === moment ? 'default' : 'outline'}
              size="sm"
              aria-current={item.id === moment ? 'step' : undefined}
              onClick={() => go(index)}
              className={cn(index < position && 'text-muted-foreground')}
            >
              <span className="tabular-nums">{index + 1}.</span> <Icon aria-hidden="true" /> {item.label}
            </Button>
          )
        })}
      </nav>

      {moment === 'orient' && (
        <div className="flex flex-col gap-6">
          <header className="flex flex-col gap-3">
            <TaskKindChip kind={story.kind} />
            {story.summary && <p className="max-w-[58ch] text-2xl leading-snug font-medium tracking-tight text-balance">{story.summary}</p>}
          </header>
          <ProblemToSolution story={story} />
          <TaskTemplate story={story} stepLink={stepLink} />
          <Objectives story={story} />
          <FlowLanes review={review} lanes={lanes} active={lane} onPick={reviewLane} />
          <SpacedReview session={session} terms={review.learning?.terms ?? []} />
          <RecordCoverage review={review} stepLink={stepLink} />
        </div>
      )}

      {moment === 'predict' && (
        <div className="flex flex-col gap-6">
          <p className="max-w-prose text-[15px] text-muted-foreground">
            Antes de ver el código: qué debe pasar y qué esperas encontrar. Lo que predices y luego compruebas se queda mucho mejor que lo
            que solo lees.
          </p>
          <TestExamples story={story} stepLink={stepLink} />
          {walkData?.stops.some((stop) => stop.predict) && (
            <section className="flex flex-col gap-2" aria-label="Lo que vas a ver en el recorrido">
              <h3 className="text-sm font-semibold">Piensa antes de recorrerlo</h3>
              {walkData.stops.flatMap((stop, index) =>
                stop.predict ? [<PredictCard key={index} question={stop.predict.question} answer={stop.predict.answer} />] : [],
              )}
            </section>
          )}
          {story.examples.length === 0 && !walkData?.stops.some((stop) => stop.predict) && (
            <p className="text-sm text-muted-foreground">
              El agente no contó los tests como ejemplos ni preguntas para predecir: lee los objetivos de «Orientar» y sigue.
            </p>
          )}
        </div>
      )}

      {moment === 'walk' && <WithStepLinks render={walk} onStep={openStep} />}

      {moment === 'investigate' && investigate(lane, setLane, opened)}

      {moment === 'check' && (
        <div className="flex flex-col gap-6">
          {walkData && <OrderTheFlow walk={walkData} name={(index) => walkData.stops[index]?.title || `Parada ${index + 1}`} />}
          {ideas.some((idea) => idea.breaks.trim()) && (
            <section className="flex flex-col gap-3 rounded-xl border bg-card px-4 py-3" aria-label="Qué se rompería">
              <h3 className="text-sm font-semibold">¿Qué se rompería sin esto?</h3>
              <dl className="flex flex-col gap-3">
                {ideas
                  .filter((idea) => idea.breaks.trim())
                  .slice(0, 5)
                  .map((idea) => (
                    <div key={idea.title} className="flex flex-col gap-1">
                      <span className="text-sm font-medium">{idea.title}</span>
                      <BreaksQuiz text={idea.breaks} concepts={story.concepts} />
                    </div>
                  ))}
              </dl>
            </section>
          )}
          <Checks checks={story.chapters.flatMap((chapter) => chapter.checks)} />
        </div>
      )}

      {moment === 'explain' && (
        <div className="flex flex-col gap-5">
          {doubts.length > 0 && (
            <div className="flex flex-col gap-2">
              <p className="text-sm">
                <strong className="text-warn">{doubts.length}</strong> pasos con dudas: resuélvelas antes de aprobar.
              </p>
              <div className="flex flex-wrap gap-1.5">{doubts.map((step) => stepLink(step.index))}</div>
            </div>
          )}
          {pending.length > 0 && (
            <div className="flex flex-col gap-2">
              <p className="text-sm">
                <strong className="text-destructive">{pending.length}</strong> pasos obligatorios sin veredicto:
              </p>
              <div className="flex flex-wrap gap-1.5">{pending.map((step) => stepLink(step.index))}</div>
            </div>
          )}
          <TeachBackPanel review={review} story={story} session={session} />
          <TimeSpent times={review.times ?? {}} />
          <p className="text-sm text-muted-foreground">Cuando esté todo, aprueba la revisión o pide cambios desde arriba.</p>
        </div>
      )}

      {moment !== 'walk' && moment !== 'investigate' && (
        <nav className="flex items-center gap-2 border-t pt-4" aria-label="Avanzar">
          <Button variant="outline" onClick={() => go(position - 1)} disabled={position === 0} aria-label="Momento anterior">
            <ArrowLeft aria-hidden="true" />
          </Button>
          {position < MOMENTS.length - 1 && (
            <Button className="ml-auto" onClick={() => go(position + 1)}>
              Sigue: {MOMENTS[position + 1].label} <ArrowRight aria-hidden="true" />
            </Button>
          )}
        </nav>
      )}
      {(moment === 'walk' || moment === 'investigate') && (
        <div className="flex justify-end">
          <Button variant="outline" onClick={() => go(position + 1)}>
            Sigue: {MOMENTS[position + 1].label} <ArrowRight aria-hidden="true" />
          </Button>
        </div>
      )}
    </div>
  )
}
