import {
  ArrowLeft,
  ArrowRight,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  ChevronRight,
  CircleX,
  Loader2,
  Maximize2,
  MessageCircleQuestion,
  RotateCcw,
  Sparkles,
} from 'lucide-react'
import { motion } from 'motion/react'
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'

import { Mono, Panel } from '@/components/bits'
import { SplitPane } from '@/components/resizable'
import { AskPanel } from '@/components/review/ask-panel'
import { DeclaredPanel } from '@/components/review/declared'
import { FreshLines, StepDiff } from '@/components/review/diff'
import { FlowMap } from '@/components/review/flow-map'
import { StoryBlocks } from '@/components/review/blocks'
import { GuidePanel } from '@/components/review/guide'
import { foldText, useSearchElsewhere } from '@/components/page-search'
import { SpacedReview, TestExamples } from '@/components/review/learning-moments'
import { LineScope } from '@/components/review/line-links'
import { ClassMark } from '@/components/review/class-mark'
import { FlowLanes, FlowPicker, hasLanes, laneLabel, lanesOf } from '@/components/review/flow-lanes'
import { RecordCoverage } from '@/components/review/record-coverage'
import { Objectives, TaskKindChip, TaskTemplate } from '@/components/review/task-template'
import { TeachBackPanel } from '@/components/review/teach-back'
import { UnderstandButtons } from '@/components/review/understanding'
import { AuditPanel, CheckFirst, Checks, findingsFor, IdeaExplanation, IdeaWarnings, Points, ScenarioChips } from '@/components/review/idea-parts'
import { ProblemToSolution, Scenarios } from '@/components/review/problem'
import { stepName, Trail, type Slide } from '@/components/review/trail'
import { LevelMark, shownBy, TriageChips, type TriageFilter } from '@/components/review/triage'
import { UnderstandLinks } from '@/components/review/understand-links'
import { PriorContext } from '@/components/review/prior-context'
import { undoKey, verdictDot, verdicts } from '@/components/review/verdicts'
import { Button } from '@/components/ui/button'
import type { LineRange, ReviewResult, ReviewStep, RevisionPoint, Storyline, Verdict } from '@/lib/api'
import { hasFlowMap } from '@/lib/flow-layout'
import { dateTime } from '@/lib/format'
import { useAskNotices } from '@/lib/ask-notices'
import { useChanges, useGuide, useRefreshReview, useRevisions, useStoryline } from '@/lib/queries'
import { flowsOf } from '@/lib/flows'
import { cn } from '@/lib/utils'

/** Qué tipo de capítulo es, en palabras. */
const kindLabel: Record<string, string> = {
  entry: 'Por donde entra',
  logic: 'Lógica',
  data: 'Datos',
  effect: 'Efectos',
  integration: 'Unión con otro servicio',
  test: 'Tests',
  config: 'Configuración',
}

const statusView = {
  done: { icon: CircleCheck, label: 'Hecho', tone: 'text-brand' },
  partial: { icon: CircleDashed, label: 'A medias', tone: 'text-warn' },
  missing: { icon: CircleX, label: 'Sin hacer', tone: 'text-destructive' },
} as const

/** Portada, cada capítulo con sus pasos visibles y el cierre, en orden. Un capítulo sin pasos visibles no sale. */
function slidesOf(story: Storyline, steps: ReviewStep[], visible: (step: number) => boolean): Slide[] {
  return [
    { kind: 'cover' },
    ...story.chapters.flatMap((chapter, index): Slide[] => {
      const shownSteps = chapter.steps.filter(visible)
      if (shownSteps.length === 0) return []
      const inIdeas = new Set(chapter.ideas.flatMap((idea) => idea.steps))
      return [
        { kind: 'chapter', chapter: index },
        ...chapter.ideas.flatMap((idea, at): Slide[] => {
          const shown = idea.steps.filter(visible)
          return shown.length > 0 ? [{ kind: 'idea', chapter: index, idea: at, steps: shown }] : []
        }),
        ...filesOf(shownSteps.filter((step) => !inIdeas.has(step)), steps).map(
          (group): Slide =>
            group.steps.length === 1
              ? { kind: 'step', chapter: index, step: group.steps[0] }
              : { kind: 'file', chapter: index, path: group.path, steps: group.steps },
        ),
      ]
    }),
    { kind: 'closing' },
  ]
}

/** Todo el texto de una diapositiva, también el que no se ve: para buscar en las que no están en pantalla. */
function slideText(slide: Slide, story: Storyline, steps: ReviewStep[]): string {
  const stepText = (index: number) => {
    const step = steps[index]
    return step ? [step.symbol ?? '', step.display_path, ...step.lines.map((line) => line.text)].join('\n') : ''
  }
  switch (slide.kind) {
    case 'cover':
      return [story.summary, story.problem, story.impact, story.solution, story.before, story.after].join('\n')
    case 'chapter': {
      const chapter = story.chapters[slide.chapter]
      return chapter ? [chapter.title, chapter.intent, chapter.narration].join('\n') : ''
    }
    case 'idea': {
      const idea = story.chapters[slide.chapter]?.ideas[slide.idea]
      if (!idea) return ''
      const told = [idea.title, idea.explanation, idea.what, idea.why, idea.breaks, ...idea.points.map((point) => point.text)]
      return [...told, ...slide.steps.map(stepText)].join('\n')
    }
    case 'file':
      return slide.steps.map(stepText).join('\n')
    case 'step':
      return stepText(slide.step)
    case 'closing':
      return ''
  }
}

/** Cómo se nombra una diapositiva en «También en» del buscador. */
function slideLabel(slide: Slide, story: Storyline, steps: ReviewStep[]): string {
  switch (slide.kind) {
    case 'cover':
      return 'Portada'
    case 'chapter':
      return story.chapters[slide.chapter]?.title ?? 'Capítulo'
    case 'idea':
      return story.chapters[slide.chapter]?.ideas[slide.idea]?.title ?? 'Idea'
    case 'file':
      return slide.path.split('/').pop() ?? slide.path
    case 'step':
      return steps[slide.step] ? stepName(steps[slide.step]) : 'Paso'
    case 'closing':
      return 'Cierre'
  }
}

/** Lo que no está en ninguna idea se presenta por fichero: nadie asimila un método por diapositiva. */
function filesOf(indexes: number[], steps: ReviewStep[]) {
  const groups: { path: string; steps: number[] }[] = []
  for (const index of indexes) {
    const path = steps[index]?.path ?? ''
    const group = groups.find((candidate) => candidate.path === path)
    if (group) group.steps.push(index)
    else groups.push({ path, steps: [index] })
  }
  return groups
}

const sameSlide = (a: Slide, b: Slide) =>
  a.kind === b.kind &&
  (a.kind !== 'step' || a.step === (b as typeof a).step) &&
  (a.kind !== 'chapter' || a.chapter === (b as typeof a).chapter) &&
  (a.kind !== 'idea' || (a.chapter === (b as typeof a).chapter && a.idea === (b as typeof a).idea)) &&
  (a.kind !== 'file' || (a.chapter === (b as typeof a).chapter && a.path === (b as typeof a).path))

/** Identifica una diapositiva. */
const keyOf = (s: Slide) =>
  s.kind === 'step'
    ? `s${s.step}`
    : s.kind === 'idea'
      ? `i${s.chapter}-${s.idea}`
      : s.kind === 'file'
        ? `f${s.chapter}-${s.path}`
        : s.kind === 'chapter'
          ? `c${s.chapter}`
          : s.kind

/** ¿Esta diapositiva muestra este paso? */
const showsStep = (slide: Slide, step: number) =>
  (slide.kind === 'step' && slide.step === step) || ((slide.kind === 'idea' || slide.kind === 'file') && slide.steps.includes(step))

/**
 * La revisión de una tarea como una presentación: qué pide y qué se hizo, y
 * después el cambio por capítulos en el orden en que funciona. Comparte el paso
 * actual con la vista por pasos: «Ver en detalle» lleva a él.
 */
export function Presentation({
  review,
  session,
  current,
  filter,
  onFilter,
  status,
  overview,
  onCurrent,
  onDecide,
  onUndo,
  onDetail,
  initialLane = null,
  initialStep = null,
  onLane,
  inComprehend = false,
}: {
  review: ReviewResult
  session: string
  current: number
  /** Qué pasos se presentan. */
  filter: TriageFilter
  onFilter: (filter: TriageFilter) => void
  /** Contadores y filtro, junto al rastro. */
  status: ReactNode
  /** Repositorios y lo que pide la tarea, en la portada. */
  overview: ReactNode
  onCurrent: (index: number) => void
  /** Da el veredicto a esos pasos (o lo quita si ya era ese) y devuelve cómo quedan. */
  onDecide: (steps: ReviewStep[], verdict: Verdict) => Verdict | null
  /** Quita el último veredicto y dice de qué paso era. */
  onUndo: () => number | null
  onDetail: () => void
  /** El flujo con el que se empieza, si se eligió antes (desde «Comprender»). */
  initialLane?: number | null
  /** El paso por el que se empieza, si se llega desde un enlace a él (desde «Comprender»). */
  initialStep?: number | null
  /** Avisa al cambiar de flujo, para que «Comprender» recuerde el elegido. */
  onLane?: (lane: number | null) => void
  /** Va dentro de «Comprender»: la portada no repite lo que ya se leyó en los momentos de antes. */
  inComprehend?: boolean
}) {
  const story = review.storyline
  const refresh = useRefreshReview(session)
  // Viendo solo lo nuevo desde un momento: lo demás se esconde.
  // Se guarda el id: si el agente reescribe la rama, un punto que ya no existe deja de aplicarse.
  const [sinceId, setSinceId] = useState<string | null>(null)
  const { data: revisions } = useRevisions(session)
  const since = revisions?.points.find((point) => point.id === sinceId) ?? null
  const setSince = (point: RevisionPoint | null) => setSinceId(point?.id ?? null)
  const { data: changes, isPending: readingChanges } = useChanges(session, since)
  const fresh = useMemo(() => (since && changes ? new Map(changes.steps.map((change) => [change.step, change])) : null), [since, changes])
  const everySlide = useMemo(() => (story ? slidesOf(story, review.steps, () => true) : []), [story, review.steps])
  // Flujos independientes: elegir uno limita la presentación a sus pasos.
  const lanes = useMemo(() => lanesOf(review, flowsOf(review.steps)), [review])
  const [lane, setLane] = useState<number | null>(initialLane)
  // Otro flujo es otra presentación: se empieza por su portada, no por un paso que ya no está.
  const pickLane = (next: number | null) => {
    setLane(next)
    setPlace({ kind: 'cover' })
    onLane?.(next)
  }
  const inLane = useMemo(() => (lane === null ? null : new Set(lanes[lane]?.steps ?? [])), [lane, lanes])
  const slides = useMemo(() => {
    if (!story) return []
    const shown = shownBy(filter)
    // Lo nuevo se ve siempre, también si el filtro lo escondería: es lo que se ha pedido ver.
    return slidesOf(story, review.steps, (step) => {
      if (!review.steps[step]) return false
      if (inLane && !inLane.has(step)) return false
      return fresh ? fresh.has(step) : shown(review.steps[step])
    })
  }, [story, review.steps, filter, fresh, inLane])
  // Se empieza en la portada, salvo que se venga de un paso: de un enlace a él o de la vista por pasos.
  const [place, setPlace] = useState<Slide>(() => {
    if (initialStep !== null) return slides.find((slide) => showsStep(slide, initialStep)) ?? everySlide.find((slide) => showsStep(slide, initialStep)) ?? { kind: 'cover' }
    const from = slides.find((slide) => showsStep(slide, current))
    return current > 0 && from ? from : { kind: 'cover' }
  })
  // Si el filtro de la revisión esconde ese paso, se quita: se ha pedido verlo.
  const unhide = useRef(initialStep !== null && !slides.some((slide) => showsStep(slide, initialStep)))
  useEffect(() => {
    if (!unhide.current) return
    unhide.current = false
    onFilter('all')
  }, [onFilter])
  // Si el filtro esconde la diapositiva actual, se sigue en la siguiente que quede.
  const position = useMemo(() => {
    const at = slides.findIndex((slide) => sameSlide(slide, place))
    if (at >= 0) return at
    const after = everySlide.slice(everySlide.findIndex((slide) => sameSlide(slide, place)) + 1)
    const next = after.find((slide) => slides.some((shown) => sameSlide(shown, slide)))
    return next ? slides.findIndex((slide) => sameSlide(slide, next)) : 0
  }, [slides, everySlide, place])
  const slide = slides[position]
  // Hacia dónde se va: la diapositiva entra por ese lado (estado derivado, sin efectos).
  const [moved, setMoved] = useState({ position, direction: 'forward' as 'forward' | 'back' })
  if (moved.position !== position) setMoved({ position, direction: position >= moved.position ? 'forward' : 'back' })
  // Cada diapositiva se empieza a leer por arriba, justo debajo del rastro.
  const slideKey = slide ? keyOf(slide) : ''
  const stage = useRef<HTMLDivElement>(null)
  const shownKey = useRef(slideKey)
  useEffect(() => {
    if (shownKey.current !== slideKey) stage.current?.scrollIntoView({ block: 'start' })
    shownKey.current = slideKey
  }, [slideKey])

  // Vuelta a una diapositiva desde el aviso de que el modelo ha respondido.
  const [askOpen, setAskOpen] = useState<string | null>(null)
  useAskNotices<Slide>(review, slide ?? { kind: 'cover' }, sameSlide, (origin) => {
    setPlace(origin)
    setAskOpen(keyOf(origin))
  })

  const go = (to: number) => {
    const target = slides[Math.min(Math.max(to, 0), slides.length - 1)]
    if (!target) return
    setPlace(target)
    if (target.kind === 'step') onCurrent(target.step)
    if (target.kind === 'idea' || target.kind === 'file') onCurrent(target.steps[0])
  }
  // Cmd+F: las demás diapositivas donde aparece lo que se busca, empezando por la siguiente.
  const texts = useMemo(() => (story ? slides.map((item) => foldText(slideText(item, story, review.steps))) : []), [slides, story, review.steps])
  useSearchElsewhere((query) => {
    if (!story) return []
    const wanted = foldText(query.trim())
    const order = slides.map((_, index) => (position + 1 + index) % slides.length).filter((index) => index !== position)
    return order
      .filter((index) => texts[index]?.includes(wanted))
      .map((index) => ({ label: slideLabel(slides[index], story, review.steps), go: () => go(index) }))
  })

  const goToStep = (step: number) => {
    const at = slides.findIndex((s) => showsStep(s, step))
    if (at >= 0) return go(at)
    // Un enlace a un paso que el filtro esconde: se quita el filtro para poder verlo.
    const target = everySlide.find((s) => showsStep(s, step))
    if (!target) return
    setSince(null)
    onFilter('all')
    setPlace(target)
    onCurrent(step)
  }
  const goToChapter = (chapter: number) => {
    const at = slides.findIndex((s) => s.kind === 'chapter' && s.chapter === chapter)
    if (at >= 0) return go(at)
    // Un capítulo que el filtro deja vacío: se quita el filtro para poder verlo.
    setSince(null)
    onFilter('all')
    setPlace({ kind: 'chapter', chapter })
  }
  // «Bien» avanza a la siguiente diapositiva; `u` lo deshace y vuelve.
  const decide = (steps: ReviewStep[], verdict: Verdict) => {
    if (onDecide(steps, verdict) === 'ok') go(position + 1)
  }
  const stepsOf = (s: Slide | undefined) =>
    !s ? [] : (s.kind === 'step' ? [s.step] : s.kind === 'idea' || s.kind === 'file' ? s.steps : []).flatMap((step) => review.steps[step] ?? [])

  // ← y → para avanzar; r, c y d dan el veredicto en una diapositiva de paso; u lo quita.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement
      if (event.metaKey || event.ctrlKey || target.closest('input, textarea, select, [role="dialog"], [role="separator"]')) return
      const verdict = verdicts.find((v) => v.key === event.key)
      if (event.key === 'ArrowRight') go(position + 1)
      else if (event.key === 'ArrowLeft') go(position - 1)
      else if (verdict && stepsOf(slide).length > 0) decide(stepsOf(slide), verdict.value)
      else if (event.key === undoKey) {
        const back = onUndo()
        if (back !== null) goToStep(back)
      } else return
      event.preventDefault()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  })

  if (!story || !slide) return null
  const ask = (step?: ReviewStep) => (
    <AskToggle
      // La conversación general no se abre en cada diapositiva: solo donde se pide o se vuelve a ella.
      open={
        step
          ? review.questions.some((q) => q.step_key === step.key) || review.asking.some((a) => a.step === step.index)
          : askOpen === slideKey
      }
      count={review.questions.filter((q) => q.step_key === (step?.key ?? null)).length}
    >
      <AskPanel
        session={session}
        step={step}
        questions={review.questions}
        asking={review.asking}
        model={review.ask_model}
        problem={review.ask_problem}
        thinking={review.ask_thinking}
        task
      />
    </AskToggle>
  )
  const shownSteps = stepsOf(slide)
  const lastSeen = revisions?.points.find((point) => point.kind === 'seen') ?? null
  const shownStep = slide.kind === 'step' ? review.steps[slide.step] : null
  const inChapter = (s: Slide) => s.kind === 'step' || s.kind === 'idea' || s.kind === 'file'
  const siblings = inChapter(slide) ? slides.filter((s) => inChapter(s) && 'chapter' in s && 'chapter' in slide && s.chapter === slide.chapter) : []
  const next = slides[position + 1]
  const nextName = (() => {
    if (!next) return null
    if (next.kind === 'chapter') return story.chapters[next.chapter].title
    if (next.kind === 'idea') return story.chapters[next.chapter].ideas[next.idea].title
    if (next.kind === 'file') return next.path.split('/').pop() ?? next.path
    if (next.kind === 'step' && review.steps[next.step]) return stepName(review.steps[next.step])
    return 'Cierre'
  })()

  return (
    <div className="flex flex-col gap-6">
      <Trail
        story={story}
        steps={review.steps}
        slide={slide}
        visible={(step) => Boolean(review.steps[step]) && (fresh ? fresh.has(step) : shownBy(filter)(review.steps[step]))}
        scope={inLane ? (step) => inLane.has(step) : undefined}
        points={revisions?.points ?? []}
        since={since}
        onSince={setSince}
        position={siblings.length > 0 ? `parte ${siblings.findIndex((s) => sameSlide(s, slide)) + 1} de ${siblings.length}` : null}
        status={status}
        refreshing={refresh.isPending}
        onRefresh={() => refresh.mutate()}
        onCover={() => go(0)}
        onClosing={() => go(slides.length - 1)}
        onChapter={goToChapter}
        onStep={goToStep}
      />

      {since && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg bg-[var(--diff-fresh)] px-3 py-2 text-sm">
          {readingChanges || !changes ? (
            <span>Buscando qué cambió…</span>
          ) : changes.steps.length === 0 ? (
            <span>Nada ha cambiado desde {dateTime(since.at)}.</span>
          ) : (
            <span>
              <strong>{changes.steps.length === 1 ? '1 paso cambió' : `${changes.steps.length} pasos cambiaron`}</strong> desde {dateTime(since.at)}.
              Lo nuevo está resaltado; lo anterior se ve más apagado.
            </span>
          )}
          <Button size="sm" variant="ghost" className="ml-auto h-7" onClick={() => setSince(null)}>
            Ver todos los cambios
          </Button>
        </div>
      )}
      {/* Vuelve a abrirla después de que el agente siguiera trabajando: lo primero, ofrecer lo nuevo. */}
      {!since && slide.kind === 'cover' && lastSeen && (
        <div className="flex flex-wrap items-center gap-3 rounded-lg bg-[var(--diff-fresh)] px-3 py-2 text-sm">
          <span>
            <strong>Hay cambios nuevos</strong> desde tu revisión del {dateTime(lastSeen.at)}.
          </span>
          <Button size="sm" variant="outline" className="ml-auto h-7" onClick={() => setSince(lastSeen)}>
            Ver solo lo nuevo
          </Button>
        </div>
      )}

      {hasLanes(lanes) && (
        <div className={cn('flex flex-wrap items-center gap-2 rounded-lg px-3 py-1.5 text-sm', lane !== null ? 'bg-brand-soft/60' : 'bg-muted/60')}>
          <span>{lane !== null && lanes[lane] ? laneLabel(lanes[lane]) : 'Revisando todo a la vez'}</span>
          <FlowPicker review={review} lanes={lanes} active={lane} onPick={pickLane} />
          {lane !== null && (
            <Button size="sm" variant="ghost" className="ml-auto h-7" onClick={() => pickLane(null)}>
              Ver todos
            </Button>
          )}
        </div>
      )}
      <FreshLines.Provider value={fresh}>
      <div key={slideKey} ref={stage} data-direction={moved.direction} className="slide-enter scroll-mt-32">
        {slide.kind === 'cover' && (
          <Cover
            review={review}
            session={session}
            story={story}
            overview={overview}
            ask={ask()}
            onStep={goToStep}
            onChapter={goToChapter}
            flows={<FlowLanes review={review} lanes={lanes} active={lane} onPick={pickLane} />}
            seen={inComprehend}
          />
        )}
        {slide.kind === 'chapter' && (
          <ChapterSlide review={review} story={story} chapter={slide.chapter} ask={ask()} onStep={goToStep} only={inLane} lane={lane !== null ? lanes[lane]?.name : undefined} />
        )}
        {slide.kind === 'step' && shownStep && (
          <StepSlide review={review} session={session} story={story} chapter={slide.chapter} step={shownStep} ask={ask(shownStep)} />
        )}
        {slide.kind === 'idea' && <IdeaSlide review={review} session={session} story={story} slide={slide} ask={ask()} />}
        {slide.kind === 'file' && <FileSlide review={review} session={session} story={story} slide={slide} ask={ask()} />}
        {slide.kind === 'closing' && <Closing review={review} session={session} story={story} ask={ask()} onStep={goToStep} />}
      </div>
      </FreshLines.Provider>

      <nav
        aria-label="Diapositivas y veredicto"
        className="sticky bottom-0 z-20 -mx-5 flex flex-wrap items-center gap-2 border-t bg-background px-5 py-2.5 sm:-mx-6 sm:px-6"
      >
        <Button variant="outline" size="lg" className="min-h-11" onClick={() => go(position - 1)} disabled={position === 0} aria-label="Anterior">
          <ArrowLeft aria-hidden="true" />
        </Button>
        <UnderstandButtons session={session} steps={shownSteps} onDoubt={() => setAskOpen(slideKey)} />
        {shownSteps.length > 0 && (
          <div className="flex flex-wrap gap-2" role="group" aria-label="Veredicto de lo que se muestra">
            {verdicts.map(({ value, label, icon: Icon, active, key }) => (
              <Button
                key={value}
                size="lg"
                variant={shownSteps.every((step) => step.verdict === value) ? 'default' : 'outline'}
                className={cn('min-h-11', shownSteps.every((step) => step.verdict === value) && active)}
                aria-pressed={shownSteps.every((step) => step.verdict === value)}
                onClick={() => decide(shownSteps, value)}
              >
                <Icon aria-hidden="true" /> {label} <kbd className="font-mono text-xs opacity-60">{key}</kbd>
              </Button>
            ))}
          </div>
        )}
        <span className="min-w-0 flex-1 text-center text-xs text-muted-foreground max-lg:hidden">
          <kbd className="font-mono">←</kbd> <kbd className="font-mono">→</kbd> avanzar · <kbd className="font-mono">{undoKey}</kbd> quitar el último veredicto
        </span>
        {shownSteps.length > 0 && (
          // Dentro de «Comprender», esto sale de ella: se dice adónde lleva.
          <Button
            variant="ghost"
            size="lg"
            className="min-h-11"
            onClick={onDetail}
            title={inComprehend ? 'Sale de «Comprender» a la vista por pasos, con este paso abierto. Al volver, sigues aquí.' : undefined}
          >
            <Maximize2 aria-hidden="true" /> {inComprehend ? 'Abrir en «Pasos»' : 'En detalle'}
          </Button>
        )}
        <Button size="lg" className="min-h-11 max-w-72 max-lg:ml-auto" onClick={() => go(position + 1)} disabled={!next} title={nextName ?? undefined}>
          <span className="truncate">{nextName ? `Sigue: ${nextName}` : 'Fin'}</span> <ArrowRight aria-hidden="true" />
        </Button>
      </nav>
    </div>
  )
}

/** Preguntar es para cuando hace falta: plegado, salvo que ya haya algo que leer. */
function AskToggle({ open, count, children }: { open: boolean; count: number; children: ReactNode }) {
  const [opened, setOpened] = useState(open)
  // Si ya venía abierto (desde un aviso), aparece sin más; si se abre ahora, se despliega.
  if (open && !opened) return children
  if (opened)
    return (
      <motion.div
        initial={open ? false : { height: 0, opacity: 0 }}
        animate={{ height: 'auto', opacity: 1 }}
        transition={{ type: 'spring', stiffness: 380, damping: 36 }}
        className="overflow-hidden"
      >
        {children}
      </motion.div>
    )
  return (
    <Button variant="ghost" className="self-start text-muted-foreground" onClick={() => setOpened(true)}>
      <MessageCircleQuestion aria-hidden="true" /> Preguntar al modelo
      {count > 0 && <span className="text-xs">· {count === 1 ? '1 mensaje' : `${count} mensajes`}</span>}
    </Button>
  )
}

/** El repositorio de un paso, si la tarea toca varios: con uno solo no dice nada. */
function repoName(review: ReviewResult, step: ReviewStep) {
  if ((review.task?.repos.length ?? 0) < 2) return null
  return review.task?.repos.find((repo) => repo.repo === step.repo)?.name ?? null
}

/** Botón de un paso: su nombre, su repositorio y si ya tiene veredicto. */
function StepLink({ review, step, onStep }: { review: ReviewResult; step: ReviewStep; onStep: (index: number) => void }) {
  return (
    <button
      type="button"
      onClick={() => onStep(step.index)}
      className="inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-xs hover:border-foreground/40"
    >
      <span aria-hidden="true" className={cn('size-2 rounded-full', step.verdict ? verdictDot[step.verdict] : 'border border-muted-foreground/60')} />
      <Mono>{stepName(step)}</Mono>
      {repoName(review, step) && <span className="text-muted-foreground">· {repoName(review, step)}</span>}
      <LevelMark level={step.triage.level} />
    </button>
  )
}

/** Un grupo de la portada o del capítulo: un título discreto sobre una línea. */
function Block({ title, tone, children }: { title: string; tone?: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-3 border-t pt-4">
      <h3 className={cn('text-[13px] font-semibold text-muted-foreground', tone)}>{title}</h3>
      {children}
    </section>
  )
}

function chapterRepos(review: ReviewResult, chapter: Storyline['chapters'][number]) {
  return [...new Set(chapter.steps.flatMap((step) => (review.steps[step] ? [repoName(review, review.steps[step])] : [])).filter((repo) => Boolean(repo)))] as string[]
}

/** Los capítulos como un recorrido, con lo que pasa de uno a otro al ejecutarse. */
function Route({ review, story, tests = false, onChapter }: { review: ReviewResult; story: Storyline; tests?: boolean; onChapter: (chapter: number) => void }) {
  const mapped = hasFlowMap(story)
  return (
    <ol className="flex flex-col">
      {story.chapters.map((chapter, index) => {
        const repos = chapterRepos(review, chapter)
        const done = chapter.steps.filter((step) => review.steps[step]?.verdict).length
        // Con mapa, sus flechas ya están dibujadas; las que tocan un test no salen en él.
        const leaving = story.flow.filter((edge) => edge.from === index && (!mapped || chapter.kind === 'test' || story.chapters[edge.to]?.kind === 'test'))
        if (Boolean(chapter.kind === 'test') !== tests) return null
        return (
          <li key={index} className="relative flex gap-3 pb-4 last:pb-0">
            {index < story.chapters.length - 1 && story.chapters[index + 1]?.kind === chapter.kind && <span aria-hidden="true" className="absolute top-3 bottom-0 left-[5px] w-px bg-border" />}
            <span
              aria-hidden="true"
              className={cn('z-10 mt-1.5 size-[11px] shrink-0 rounded-full border-2 bg-background', done === chapter.steps.length ? 'border-brand bg-brand' : chapter.unnarrated ? 'border-warn' : 'border-muted-foreground/60')}
            />
            <div className="flex min-w-0 flex-col gap-0.5 text-sm">
              <button type="button" onClick={() => onChapter(index)} className={cn('self-start text-left font-semibold underline-offset-2 hover:underline', chapter.unnarrated && 'text-warn')}>
                {chapter.title}
              </button>
              {chapter.intent && <p className="leading-relaxed text-muted-foreground">{chapter.intent}</p>}
              <p className="text-xs text-muted-foreground">
                {done}/{chapter.steps.length} pasos{repos.length > 0 && ` · ${repos.join(' → ')}`}
              </p>
              {leaving.map((edge) => (
                <p key={`${edge.to}${edge.label}`} className="mt-1 font-mono text-xs text-brand">
                  ↓ {edge.to !== index + 1 && `${story.chapters[edge.to]?.title}: `}
                  {edge.label}
                </p>
              ))}
            </div>
          </li>
        )
      })}
    </ol>
  )
}

/** Qué se hizo, qué pedía la tarea, el recorrido por los capítulos y lo que queda fuera. */
/** Lo ya leído en «Comprender», plegado: está si se quiere volver a ello, pero no hace pasar por ello otra vez. */
function AlreadyRead({ children }: { children: ReactNode }) {
  return (
    <details className="group rounded-xl border bg-card">
      <summary className="flex cursor-pointer list-none items-center gap-2 px-4 py-2.5 text-sm text-muted-foreground select-none [&::-webkit-details-marker]:hidden">
        <ChevronRight className="size-4 transition-transform group-open:rotate-90" aria-hidden="true" />
        Ya lo viste en «Orientar» y «Predecir»: el resumen, el problema y la solución, los objetivos y los ejemplos
      </summary>
      <div className="flex flex-col gap-8 border-t px-4 py-5">{children}</div>
    </details>
  )
}

function Cover({
  review,
  session,
  story,
  overview,
  ask,
  onStep,
  onChapter,
  flows,
  seen = false,
}: {
  review: ReviewResult
  session: string
  story: Storyline
  overview: ReactNode
  ask: ReactNode
  onStep: (index: number) => void
  onChapter: (chapter: number) => void
  /** Los flujos independientes de la tarea, si hay varios. */
  flows?: ReactNode
  /** Dentro de «Comprender»: lo que ya salió en «Orientar» y «Predecir» se pliega en vez de repetirse. */
  seen?: boolean
}) {
  const write = useStoryline(session)
  const running = review.storylining?.running ?? false
  const model = review.ask_model.replace(/^[^:]+:/, '')
  const warned = review.task?.repos.some((repo) => repo.warnings.length > 0)
  const told = story.source === 'declared'
  const stepLink = (step: number) => review.steps[step] && <StepLink key={step} review={review} step={review.steps[step]} onStep={onStep} />
  // Lo que «Orientar» y «Predecir» ya enseñan, en el orden en que se ve allí.
  const read = (
    <>
      <TaskKindChip kind={story.kind} />
      {story.summary && <p className="max-w-[58ch] text-2xl leading-snug font-medium tracking-tight text-balance">{story.summary}</p>}
      <ProblemToSolution story={story} />
      <TaskTemplate story={story} stepLink={stepLink} />
      <Objectives story={story} />
      <TestExamples story={story} stepLink={stepLink} />
      <RecordCoverage review={review} stepLink={stepLink} />
    </>
  )
  return (
    <div className="flex flex-col gap-8">
      {warned && overview}
      {seen && <AlreadyRead>{read}</AlreadyRead>}
      <header className="flex flex-col gap-3">
        {(told || story.model) && (
          <p className="text-[13px] text-muted-foreground">
            {told ? (
              <>
                <span className="font-semibold text-accent-foreground">Lo cuenta el agente que hizo el cambio</span>
                {story.recorded_at && <> · {dateTime(story.recorded_at)}</>} · es su versión, contrástala con el código
              </>
            ) : (
              <>
                Lo cuenta <span className="font-semibold text-accent-foreground">{story.model?.replace(/^[^:]+:/, '')}</span>, leyendo el cambio
              </>
            )}
            {told && story.stale && <span className="text-warn"> · el código cambió después de contarlo</span>}
          </p>
        )}
        {!seen && <TaskKindChip kind={story.kind} />}
        {!seen && story.summary && <p className="max-w-[58ch] text-2xl leading-snug font-medium tracking-tight text-balance">{story.summary}</p>}
      </header>

      {!seen && (
        <>
          <TaskTemplate story={story} stepLink={stepLink} />
          <TestExamples story={story} stepLink={stepLink} />
          <Objectives story={story} />
          <SpacedReview session={session} terms={review.learning?.terms ?? []} />
          {flows}
          <ProblemToSolution story={story} />
        </>
      )}

      {story.scenarios.length > 0 && (
        <Block title="Escenarios: antes y ahora">
          <Scenarios story={story} stepLink={stepLink} />
        </Block>
      )}

      {story.blocks.length > 0 && (
        <Block title="De un vistazo">
          <StoryBlocks blocks={story.blocks} />
        </Block>
      )}

      {story.source === 'declared' && (
        <AuditPanel review={review} session={session} stepLink={stepLink} />
      )}

      {!seen && <RecordCoverage review={review} stepLink={stepLink} />}

      {/* Sin problema ni solución (guiones anteriores), el antes y el ahora van solos. */}
      {story.before && story.after && !story.problem && !story.solution && (
        <div className="grid gap-px overflow-hidden rounded-2xl border bg-border sm:grid-cols-2">
          <div className="flex flex-col gap-1.5 bg-card p-5">
            <h3 className="text-[13px] font-semibold text-muted-foreground">Antes</h3>
            <p className="text-[15px] leading-relaxed">{story.before}</p>
          </div>
          <div className="flex flex-col gap-1.5 bg-brand-soft/50 p-5">
            <h3 className="text-[13px] font-semibold text-accent-foreground">Ahora</h3>
            <p className="text-[15px] leading-relaxed">{story.after}</p>
          </div>
        </div>
      )}

      {story.example && (
        <Block title="Un caso, de principio a fin">
          {story.example.scenario && <p className="max-w-[70ch] text-[17px] leading-relaxed">{story.example.scenario}</p>}
          <ol className="flex flex-col gap-1.5 text-sm">
            {story.example.walk.map((walk, index) => (
              <li key={index} className="flex gap-2.5">
                <span aria-hidden="true" className="w-5 shrink-0 text-right font-mono text-xs leading-5 text-muted-foreground">
                  {index + 1}
                </span>
                <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 leading-relaxed">
                  {walk.what}
                  {walk.step !== null && review.steps[walk.step] && <StepLink review={review} step={review.steps[walk.step]} onStep={onStep} />}
                </span>
              </li>
            ))}
          </ol>
        </Block>
      )}

      {!told && (!story.model || story.stale || running || review.storylining?.error) && (
        <Panel className="flex flex-wrap items-center gap-3">
          <Sparkles className="size-4 text-brand" aria-hidden="true" />
          <p className="min-w-0 flex-[1_1_20rem] text-sm">
            {running
              ? review.storylining?.part && review.storylining.part[1] > 1
                ? review.storylining.part[0] === review.storylining.part[1]
                  ? `${model} está juntando las ${review.storylining.part[1] - 1} partes en un solo guion…`
                  : `${model} está leyendo el cambio por partes (${review.storylining.part[0]} de ${review.storylining.part[1] - 1}): es grande para su contexto…`
                : `${model} está escribiendo el guion: requisitos, capítulos en orden y lo que queda fuera…`
              : story.stale
                ? 'El cambio no es el mismo que cuando se escribió el guion.'
                : 'Guion automático: un capítulo por repositorio. Con el modelo, el cambio se cuenta en el orden en que funciona y contra lo que pide la tarea. Si el agente lo cuenta al terminar (huella_storyline), se usa el suyo.'}
          </p>
          {running ? (
            <Loader2 className="size-4 animate-spin text-brand" aria-hidden="true" />
          ) : (
            <Button size="sm" variant="outline" onClick={() => write.mutate()} disabled={Boolean(review.ask_problem) || write.isPending} title={review.ask_problem ?? undefined}>
              {story.model ? <RotateCcw aria-hidden="true" /> : <Sparkles aria-hidden="true" />} {story.model ? 'Rehacer el guion' : 'Escribir el guion'}
            </Button>
          )}
          {review.storylining?.error && <p className="w-full text-sm text-destructive">{review.storylining.error}</p>}
        </Panel>
      )}

      {hasFlowMap(story) && (
        <Block title="El mapa">
          <FlowMap
            review={review}
            story={story}
            reposOf={(chapter) => chapterRepos(review, story.chapters[chapter])}
            onChapter={onChapter}
            stepLink={(step) => review.steps[step] && <StepLink review={review} step={review.steps[step]} onStep={onStep} />}
          />
        </Block>
      )}

      <div className="grid items-start gap-8 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
        <div className="flex flex-col gap-8">
          <Block title="El recorrido">
            <Route review={review} story={story} onChapter={onChapter} />
          </Block>
          {story.chapters.some((chapter) => chapter.kind === 'test') && (
            <Block title="Los tests">
              <Route review={review} story={story} tests onChapter={onChapter} />
            </Block>
          )}
        </div>
        <div className="flex flex-col gap-8">
          {story.context.length > 0 && (
            <Block title="Para situarse: ya está en la rama de destino">
              <p className="text-xs text-muted-foreground">Este código no entra en esta revisión, pero ayuda a entender el resto.</p>
              <ul className="flex flex-col gap-3 text-sm">
                {story.context.map((context) => (
                  <li key={context.title} className="flex flex-col gap-0.5">
                    <span className="font-semibold">{context.title}</span>
                    <span className="leading-relaxed text-muted-foreground">{context.narration}</span>
                  </li>
                ))}
              </ul>
            </Block>
          )}
          {story.concepts.length > 0 && (
            <Block title="Términos que conviene conocer">
              <Terms concepts={story.concepts} />
            </Block>
          )}
          {story.requirements.length > 0 && (
            <Block title="Lo que pide la tarea">
              <ul className="flex flex-col gap-3">
                {story.requirements.map((requirement, index) => {
                  const view = statusView[requirement.status]
                  const Icon = view.icon
                  return (
                    <li key={index} className="flex gap-2.5 text-sm">
                      <Icon className={cn('mt-0.5 size-4 shrink-0', view.tone)} aria-label={view.label} />
                      <div className="flex min-w-0 flex-col gap-1">
                        <span>{requirement.text}</span>
                        {requirement.note && <span className="text-muted-foreground">{requirement.note}</span>}
                        {requirement.steps.length > 0 && (
                          <span className="flex flex-wrap gap-1.5">
                            {requirement.steps.map((step) => review.steps[step] && <StepLink key={step} review={review} step={review.steps[step]} onStep={onStep} />)}
                          </span>
                        )}
                      </div>
                    </li>
                  )
                })}
              </ul>
            </Block>
          )}
          {story.outside.length > 0 && (
            <Block title="Fuera de lo que pide la tarea" tone="text-warn">
              <ul className="flex flex-col gap-3 text-sm">
                {/* Una misma nota puede tocar varios pasos: se dice una vez. */}
                {[...new Set(story.outside.map(([, note]) => note))].map((note) => (
                  <li key={note} className="flex flex-col gap-1.5">
                    <span className="text-muted-foreground">{note}</span>
                    <span className="flex flex-wrap gap-1.5">
                      {story.outside
                        .filter(([, other]) => other === note)
                        .map(([step]) => review.steps[step] && <StepLink key={step} review={review} step={review.steps[step]} onStep={onStep} />)}
                    </span>
                  </li>
                ))}
              </ul>
            </Block>
          )}
          {story.unverified.length > 0 && <Warnings title="Sin comprobar" items={story.unverified} />}
          {story.risks.length > 0 && <Warnings title="Riesgos" items={story.risks} />}
        </div>
      </div>
      {!warned && overview}
      {ask}
    </div>
  )
}

/** Los términos, con lo que significan. */
function Terms({ concepts }: { concepts: Storyline['concepts'] }) {
  return (
    <dl className="flex flex-col gap-2 text-sm">
      {concepts.map((concept) => (
        <div key={concept.term}>
          <dt className="inline font-semibold">{concept.term}: </dt>
          <dd className="inline text-muted-foreground">{concept.meaning}</dd>
        </div>
      ))}
    </dl>
  )
}

/** Los términos del glosario que aparecen en este texto. */
const termsIn = (story: Storyline, text: string) => story.concepts.filter((concept) => text.toLowerCase().includes(concept.term.toLowerCase()))

function Warnings({ title, items }: { title: string; items: string[] }) {
  return (
    <Block title={title}>
      <ul className="flex flex-col gap-1.5 text-sm">
        {items.map((item) => (
          <li key={item} className="flex gap-2 text-warn">
            <CircleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" /> {item}
          </li>
        ))}
      </ul>
    </Block>
  )
}

/** Un capítulo se lee: qué hace y cómo encaja a un lado, y lo que hay dentro al otro. */
function ChapterSlide({
  review,
  story,
  chapter,
  ask,
  onStep,
  only = null,
  lane,
}: {
  review: ReviewResult
  story: Storyline
  chapter: number
  ask: ReactNode
  onStep: (index: number) => void
  /** Los pasos del flujo que se revisa: el capítulo solo enseña los suyos. */
  only?: Set<number> | null
  /** El nombre de ese flujo, para decir por qué faltan pasos. */
  lane?: string
}) {
  const current = story.chapters[chapter]
  const shown = only ? current.steps.filter((step) => only.has(step)) : current.steps
  return (
    <div className="flex flex-col gap-8">
      <div className="grid items-start gap-8 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <header className="flex flex-col gap-3">
          <p className={cn('text-[13px] font-semibold text-muted-foreground', current.unnarrated && 'text-warn')}>
            {current.kind === 'test'
              ? 'Tests'
              : `Capítulo ${story.chapters.slice(0, chapter).filter((other) => other.kind !== 'test').length + 1} de ${story.chapters.filter((other) => other.kind !== 'test').length}`}
            {current.kind !== 'test' && current.kind && kindLabel[current.kind] && ` · ${kindLabel[current.kind]}`}
          </p>
          <h2 className="text-4xl font-bold tracking-tight text-balance">{current.title}</h2>
          {current.intent && <p className="text-xl leading-snug font-medium tracking-tight">{current.intent}</p>}
          {current.narration && <p className="max-w-[62ch] text-[17px] leading-relaxed text-muted-foreground">{current.narration}</p>}
          <StoryBlocks blocks={current.blocks} className="mt-2" />
        </header>
        <div className="flex flex-col gap-6">
          <Block title={only ? 'De este flujo, en este capítulo' : 'En este capítulo'}>
            {only && shown.length < current.steps.length && (
              <p className="text-xs text-muted-foreground">
                {shown.length} de los {current.steps.length} pasos del capítulo son de <span className="font-mono">{lane}</span>; los demás no salen mientras revisas solo este flujo.
              </p>
            )}
            <div className="flex flex-wrap gap-1.5">
              {shown.map((step) => review.steps[step] && <StepLink key={step} review={review} step={review.steps[step]} onStep={onStep} />)}
            </div>
          </Block>
          {current.requirements.length > 0 && (
            <Block title="Cubre">
              <ul className="flex flex-col gap-1.5 text-sm">
                {current.requirements.map((index) => (
                  <li key={index} className="flex gap-2">
                    <CircleCheck className="mt-0.5 size-4 shrink-0 text-brand" aria-hidden="true" /> {story.requirements[index]?.text}
                  </li>
                ))}
              </ul>
            </Block>
          )}
          <CheckFirst items={current.look_at} title="Qué comprobar en este capítulo" />
          {current.questions.length > 0 && (
            <Block title="Al acabar deberías poder responder">
              <ul className="flex flex-col gap-1.5 text-sm">
                {current.questions.map((question) => (
                  <li key={question}>{question}</li>
                ))}
              </ul>
            </Block>
          )}
          <Checks checks={current.checks} />
        </div>
      </div>
      {ask}
    </div>
  )
}

/**
 * Una idea: la explicación del agente fija a un lado y todo su código al otro. El
 * veredicto de abajo vale para todos sus trozos.
 */
function IdeaSlide({
  review,
  session,
  story,
  slide,
  ask,
}: {
  review: ReviewResult
  session: string
  story: Storyline
  slide: Extract<Slide, { kind: 'idea' }>
  ask: ReactNode
}) {
  const chapter = story.chapters[slide.chapter]
  const idea = chapter.ideas[slide.idea]
  const steps = slide.steps.flatMap((step) => review.steps[step] ?? [])
  const declared = [...new Map(steps.flatMap((step) => step.declared).map((entry) => [entry.id, entry])).values()]
  const terms = termsIn(story, [idea.explanation, idea.what, idea.why, idea.breaks, ...idea.points.map((point) => point.text)].join(' '))
  return (
    <LineScope.Provider value={{ steps: review.steps, visible: slide.steps }}>
    <SplitPane>
      <div className="flex min-w-0 flex-col gap-4 lg:sticky lg:top-32 lg:max-h-[calc(100svh-13.5rem)] lg:overflow-y-auto lg:pr-1">
        <header className="flex flex-col gap-2">
          <p className="text-[13px] font-semibold text-muted-foreground">{chapter.title}</p>
          <h2 className="text-2xl font-bold tracking-tight text-balance">{idea.title}</h2>
        </header>
        <CheckFirst items={idea.look_at} />
        <IdeaWarnings warnings={idea.warnings} findings={findingsFor(review, idea.steps)} />
        <IdeaExplanation idea={idea} concepts={story.concepts} />
        <Points points={idea.points} concepts={story.concepts} />
        <ScenarioChips story={story} steps={idea.steps} />
        <StoryBlocks blocks={idea.blocks} />
        {terms.length > 0 && (
          <Block title="Términos">
            <Terms concepts={terms} />
          </Block>
        )}
        <DeclaredPanel entries={declared} />
        {ask}
      </div>
      <div className="flex min-w-0 flex-col gap-5">
        {steps.map((step, index) => {
          // Los números de los puntos en su línea; lo que queda lejos de ellos, plegado.
          const marks = new Map(
            idea.points.flatMap((point, number) => (point.step === step.index && point.line !== null ? [[point.line, number + 1] as const] : [])),
          )
          // El mismo código en una idea anterior: se dice, para no perder el hilo.
          const before = story.chapters
            .flatMap((other, at) => other.ideas.map((item, position) => ({ item, at, position })))
            .find(
              ({ item, at, position }) =>
                (at < slide.chapter || (at === slide.chapter && position < slide.idea)) && item.steps.includes(step.index),
            )
          return (
            <div key={step.key} className="flex flex-col gap-1.5">
              {before && (
                <p className="text-xs text-muted-foreground">
                  Este código ya salió en «{before.item.title}»: aquí se ve otra parte de él.
                </p>
              )}
              <IdeaCode
                review={review}
                session={session}
                step={step}
                peekHint={index === 0}
                marks={marks}
                essentials={marks.size > 0 ? [...marks.keys()] : undefined}
              />
            </div>
          )
        })}
      </div>
    </SplitPane>
    </LineScope.Provider>
  )
}

/**
 * Un fichero del que el agente no explicó ideas: todos sus trozos juntos, y la
 * explicación del modelo local si se pide.
 */
function FileSlide({
  review,
  session,
  story,
  slide,
  ask,
}: {
  review: ReviewResult
  session: string
  story: Storyline
  slide: Extract<Slide, { kind: 'file' }>
  ask: ReactNode
}) {
  const chapter = story.chapters[slide.chapter]
  const steps = slide.steps.flatMap((step) => review.steps[step] ?? [])
  const guide = useGuide(session)
  const declared = [...new Map(steps.flatMap((step) => step.declared).map((entry) => [entry.id, entry])).values()]
  const missing = steps.filter((step) => !step.guide && step.triage.level !== 'skip').map((step) => step.key)
  const pending = review.guiding?.pending ?? []
  const preparing = missing.some((key) => pending.includes(key))
  return (
    <SplitPane>
      <div className="flex min-w-0 flex-col gap-4 lg:sticky lg:top-32 lg:max-h-[calc(100svh-13.5rem)] lg:overflow-y-auto lg:pr-1">
        <header className="flex flex-col gap-2">
          <p className="text-[13px] font-semibold text-muted-foreground">{chapter.title}</p>
          <h2 className="font-mono text-2xl font-semibold tracking-tight break-words">{slide.path.split('/').pop()}</h2>
          <Mono className="text-xs break-all text-muted-foreground">{steps[0]?.display_path}</Mono>
          <p className="text-sm leading-relaxed text-muted-foreground">
            {chapter.narration || chapter.intent || 'El agente no explicó este fichero.'}
          </p>
        </header>
        <IdeaWarnings warnings={[]} findings={findingsFor(review, slide.steps)} />
        {missing.length > 0 && (
          <Panel className="flex flex-col items-start gap-3">
            <p className="text-sm">El agente no explicó estos {steps.length} trozos.</p>
            {preparing ? (
              <p className="flex items-center gap-2 text-sm text-muted-foreground" role="status">
                <Loader2 className="size-4 animate-spin" aria-hidden="true" /> {review.ask_model.replace(/^[^:]+:/, '')} los está explicando…
              </p>
            ) : (
              <Button size="sm" variant="outline" onClick={() => guide.mutate(missing)} disabled={Boolean(review.ask_problem) || guide.isPending} title={review.ask_problem ?? undefined}>
                <Sparkles aria-hidden="true" /> Explicarlos con el modelo
              </Button>
            )}
          </Panel>
        )}
        <DeclaredPanel entries={declared} />
        {ask}
      </div>
      <div className="flex min-w-0 flex-col gap-5">
        {steps.map((step, index) => (
          <IdeaCode key={step.key} review={review} session={session} step={step} peekHint={index === 0} explain />
        ))}
      </div>
    </SplitPane>
  )
}

/** Un trozo de código de una idea, con su nombre y por qué se revisa. */
function IdeaCode({
  review,
  session,
  step,
  peekHint,
  explain = false,
  marks,
  essentials,
}: {
  review: ReviewResult
  session: string
  step: ReviewStep
  peekHint: boolean
  marks?: Map<number, number>
  essentials?: number[]
  /** Muestra lo que explicó el modelo local de este trozo. */
  explain?: boolean
}) {
  const [composing, setComposing] = useState<number | null>(null)
  return (
    <section className="flex min-w-0 flex-col gap-2" aria-label={stepName(step)}>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span aria-hidden="true" className={cn('size-2 rounded-full', step.verdict ? verdictDot[step.verdict] : 'border border-muted-foreground/60')} />
        <ClassMark step={step} steps={review.steps} className="text-sm" />
        <Mono className="text-xs text-muted-foreground">{step.display_path}</Mono>
        <LevelMark level={step.triage.level} />
        <UnderstandLinks path={step.path} symbol={step.symbol} className="ml-auto text-xs text-muted-foreground" />
      </div>
      {explain && step.guide && <p className="text-sm leading-relaxed">{step.guide.explanation}</p>}
      <PriorContext session={session} step={step.index} />
      <StepDiff
        step={step}
        comments={review.comments.filter((comment) => comment.step_key === step.key)}
        hints={review.hints}
        session={session}
        model={review.ask_model}
        composing={composing}
        onCompose={setComposing}
        peekHint={peekHint}
        marks={marks}
        essentials={essentials}
      />
    </section>
  )
}

/** Un paso: lo que hay que saber fijo a un lado y el código al otro, para leerlos a la vez. */
function StepSlide({
  review,
  session,
  story,
  chapter,
  step,
  ask,
}: {
  review: ReviewResult
  session: string
  story: Storyline
  chapter: number
  step: ReviewStep
  ask: ReactNode
}) {
  const [focus, setFocus] = useState<LineRange | null>(null)
  const [composing, setComposing] = useState<number | null>(null)
  const anchored = step.guide && !step.guide.stale ? step.guide : null
  return (
    <SplitPane>
      <div className="flex min-w-0 flex-col gap-4 lg:sticky lg:top-32 lg:max-h-[calc(100svh-13.5rem)] lg:overflow-y-auto lg:pr-1">
        <header className="flex flex-col gap-1.5">
          <p className="text-[13px] text-muted-foreground">{story.chapters[chapter].intent || story.chapters[chapter].title}</p>
          <h2 className="font-mono text-2xl font-semibold tracking-tight break-words">{stepName(step)}</h2>
          <Mono className="text-xs break-all text-muted-foreground">{step.display_path}</Mono>
          <TriageChips triage={step.triage} policy={review.policy} task={Boolean(review.task)} />
        </header>
        <IdeaWarnings warnings={[]} findings={findingsFor(review, [step.index])} />
        <DeclaredPanel entries={step.declared} />
        <GuidePanel review={review} session={session} step={step} focus={focus} onFocus={setFocus} />
        {ask}
      </div>
      <div className="min-w-0">
        <StepDiff
          step={step}
          comments={review.comments.filter((comment) => comment.step_key === step.key)}
          hints={review.hints}
          session={session}
          model={review.ask_model}
          composing={composing}
          onCompose={setComposing}
          stops={anchored?.walkthrough.map((stop) => stop.lines)}
          focus={anchored ? focus : null}
        />
      </div>
    </SplitPane>
  )
}

/** Lo que queda: obligatorios sin veredicto, comentarios abiertos y lo que está fuera de la tarea. */
function Closing({
  review,
  session,
  story,
  ask,
  onStep,
}: {
  review: ReviewResult
  session: string
  story: Storyline
  ask: ReactNode
  onStep: (index: number) => void
}) {
  const pending = review.steps.filter((step) => step.triage.level === 'must' && !step.verdict)
  const open = review.comments.filter((comment) => comment.status === 'open').length
  const missing = story.requirements.filter((requirement) => requirement.status !== 'done')
  const doubts = review.steps.filter((step) => step.understanding === 'doubt')
  return (
    <div className="flex flex-col gap-5">
      <h2 className="text-4xl font-bold tracking-tight text-balance">{pending.length === 0 && open === 0 ? 'Todo lo obligatorio está revisado' : 'Lo que queda'}</h2>
      {doubts.length > 0 && (
        <div className="flex flex-col gap-2">
          <p className="text-sm">
            <strong className="text-warn">{doubts.length}</strong> pasos con dudas: resuélvelas antes de aprobar, o di en tu veredicto por qué
            no hace falta.
          </p>
          <div className="flex flex-wrap gap-1.5">
            {doubts.map((step) => (
              <StepLink key={step.key} review={review} step={step} onStep={onStep} />
            ))}
          </div>
        </div>
      )}
      <TeachBackPanel review={review} story={story} session={session} />
      {pending.length > 0 && (
        <div className="flex flex-col gap-2">
          <p className="text-sm">
            <strong className="text-destructive">{pending.length}</strong> pasos obligatorios sin veredicto:
          </p>
          <div className="flex flex-wrap gap-1.5">
            {pending.map((step) => (
              <StepLink key={step.key} review={review} step={step} onStep={onStep} />
            ))}
          </div>
        </div>
      )}
      {open > 0 && (
        <p className="text-sm">
          <strong className="text-warn">{open}</strong> comentarios abiertos: «Pedir cambios» los convierte en instrucciones para el agente.
        </p>
      )}
      {missing.length > 0 && (
        <ul className="flex flex-col gap-1 text-sm">
          {missing.map((requirement) => (
            <li key={requirement.text} className={statusView[requirement.status].tone}>
              {statusView[requirement.status].label}: {requirement.text}
            </li>
          ))}
        </ul>
      )}
      {story.outside.length > 0 && (
        <p className="text-sm text-warn">{story.outside.length} pasos hacen algo que la tarea no pide: decide si se quedan.</p>
      )}
      {story.unverified.length > 0 && (
        <p className="text-sm text-warn">Quedó sin comprobar: {story.unverified.join('; ')}.</p>
      )}
      {story.chapters.some((chapter) => chapter.unnarrated) && (
        <p className="text-sm text-warn">Hay código que el agente no contó: está en «No lo contó el agente».</p>
      )}
      <p className="text-sm text-muted-foreground">Arriba: «Pedir cambios» o «Aprobar».</p>
      {ask}
    </div>
  )
}
