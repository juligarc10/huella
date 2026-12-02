import {
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  BadgeCheck,
  CircleAlert,
  FileQuestion,
  GitCompareArrows,
  MessageSquare,
  MessageSquarePlus,
  RefreshCw,
  Sparkles,
} from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { Link, useParams } from 'react-router'

import { EmptyState, Mono, PageHeader, Panel } from '@/components/bits'
import { RefreshButton } from '@/components/refresh-button'
import { AskPanel } from '@/components/review/ask-panel'
import { EvidencePanel } from '@/components/review/evidence'
import { CoveragePanel } from '@/components/review/coverage'
import { ImpactPanel } from '@/components/review/impact'
import { ClassMark, classColor, classOf } from '@/components/review/class-mark'
import { Comprehend } from '@/components/review/comprehend'
import { ComprehensionBar, LevelMark, shownBy, TriageChips, type TriageFilter } from '@/components/review/triage'
import { StepDiff } from '@/components/review/diff'
import { TaskOverview, taskTitle } from '@/components/review/task'
import { UnderstandLinks } from '@/components/review/understand-links'
import { Walkthrough } from '@/components/review/walkthrough'
import { PriorContext } from '@/components/review/prior-context'
import { FeedbackDialog } from '@/components/review/feedback-dialog'
import { DeclaredPanel } from '@/components/review/declared'
import { GuidePanel } from '@/components/review/guide'
import { Presentation } from '@/components/review/presentation'
import { undoKey, verdictDot, verdicts } from '@/components/review/verdicts'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Button } from '@/components/ui/button'
import { Progress } from '@/components/ui/progress'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Skeleton } from '@/components/ui/skeleton'
import type { LineRange, ReviewResult, ReviewStep, Verdict } from '@/lib/api'
import { useAskNotices } from '@/lib/ask-notices'
import { baseName, cleanPrompt, clip, dateTime, reviewStatusLabel, shortId } from '@/lib/format'
import { useOpenInEditor, useRefreshReview, useReview, useSetReviewStatus, useSetVerdict } from '@/lib/queries'
import { cn, releaseFocus } from '@/lib/utils'

const isUnexplained = (step: ReviewStep) => step.lines.some((line) => line.kind === 'added' && line.external)

type Mode = 'learn' | 'presentation' | 'steps' | 'walk'
const modes: Mode[] = ['learn', 'presentation', 'steps', 'walk']
// Tareas y sesiones recuerdan cada una su última vista.
const modeKey = (task: boolean) => (task ? 'huella-modo-tarea' : 'huella-modo-sesion')

function savedMode(task: boolean): Mode {
  // Una tarea se abre en «Comprender» (la sesión de comprensión); una sesión suelta, en pasos.
  const fallback: Mode = task ? 'learn' : 'steps'
  try {
    const saved = localStorage.getItem(modeKey(task)) as Mode | null
    return saved && modes.includes(saved) ? saved : fallback
  } catch {
    return fallback
  }
}

export function ReviewPage() {
  const { session = '' } = useParams()
  const { data, isPending, isError, error } = useReview(session)

  if (isPending) return <Skeleton className="h-96 rounded-2xl" />
  if (isError) {
    return (
      <EmptyState icon={<FileQuestion className="size-8" />} title="No se pudo cargar la sesión">
        {error.message}
      </EmptyState>
    )
  }
  return <Review review={data} session={session} />
}

export function Review({
  review,
  session,
  onTaskSetup,
}: {
  review: ReviewResult
  session: string
  /** En una tarea: volver a sus repositorios y destinos. */
  onTaskSetup?: () => void
}) {
  const steps = review.steps
  // Por defecto se esconde lo que la política deja saltar.
  const [filter, setFilter] = useState<TriageFilter>('focus')
  // Una tarea se abre en presentación y una sesión en pasos, o en la vista que se eligió la última vez.
  const [mode, setMode] = useState<Mode>(() => review.default_view ?? savedMode(Boolean(review.task)))
  const canPresent = Boolean(review.task?.repos && review.storyline)
  const presenting = canPresent && mode === 'presentation'
  const comprehending = canPresent && mode === 'learn'
  const walking = mode === 'walk'
  // Sin guion no hay presentación: se ve en pasos.
  const view: Mode = (mode === 'presentation' || mode === 'learn') && !canPresent ? 'steps' : mode
  // La vista guiada o la presentación ocupan la página: sin lista de pasos ni atajos de pasos.
  const guided = presenting || walking || comprehending
  const chooseMode = (next: Mode) => {
    setMode(next)
    try {
      localStorage.setItem(modeKey(Boolean(review.task)), next)
    } catch {
      // Sin almacenamiento, el modo dura lo que la página.
    }
  }
  const [current, setCurrent] = useState(() => Math.max(0, steps.findIndex((step) => !step.verdict && shownBy('focus')(step))))
  // Línea con la caja de comentario abierta (`-1`: el paso entero).
  const [composing, setComposing] = useState<number | null>(null)
  // Líneas que señala la guía.
  const [focus, setFocus] = useState<LineRange | null>(null)
  const setVerdict = useSetVerdict(session)
  const setStatus = useSetReviewStatus(session)
  const refresh = useRefreshReview(session)
  const open = useOpenInEditor()
  const step = steps[current]
  const decided = steps.filter((s) => s.verdict).length
  const unexplained = steps.filter(isUnexplained).length
  const files = new Set(steps.map((s) => s.path)).size
  const openComments = review.comments.filter((c) => c.status === 'open')
  const mustLeft = review.comprehension.must.total - review.comprehension.must.done
  // Explicarlo con tus palabras, si la política lo pide (por defecto, con pasos obligatorios): o eso o decir por qué no.
  const explanationMissing = Boolean(review.teach_back?.required && !review.teach_back.explanation)
  const approveBlocker =
    openComments.length > 0
      ? 'Quedan comentarios abiertos'
      : mustLeft > 0
        ? `Quedan ${mustLeft} pasos obligatorios sin veredicto`
        : explanationMissing
          ? 'Falta explicarlo con tus palabras (en el cierre de la presentación)'
          : undefined

  const commentsByStep = useMemo(() => {
    const groups = new Map<string, number>()
    for (const comment of review.comments) {
      if (comment.status === 'open') groups.set(comment.step_key, (groups.get(comment.step_key) ?? 0) + 1)
    }
    return groups
  }, [review.comments])

  // Los pasos se agrupan por turno en una sesión y por repositorio en una tarea.
  const groups = useMemo(() => {
    // En una tarea con guion, los capítulos y sus pasos van en el orden del guion.
    const story = review.task ? review.storyline : undefined
    if (story) {
      const visibleSteps = new Set(steps.filter(shownBy(filter)).map((s) => s.index))
      return story.chapters
        .map((chapter, index): [string, { title: string; subtitle?: string; steps: ReviewStep[] }] => {
          const repos = [...new Set(chapter.steps.map((i) => steps[i]?.repo))]
          const names = repos.map((repo) => review.task?.repos.find((r) => r.repo === repo)?.name).filter(Boolean)
          return [
            `c${index}`,
            {
              title: chapter.title,
              subtitle: names.join(' → ') || undefined,
              steps: chapter.steps.filter((i) => visibleSteps.has(i)).map((i) => steps[i]),
            },
          ]
        })
        .filter(([, group]) => group.steps.length > 0)
    }
    const found = new Map<string, { title: string; subtitle?: string; steps: ReviewStep[] }>()
    for (const s of steps.filter(shownBy(filter))) {
      let id: string
      let title: string
      let subtitle: string | undefined
      if (review.task) {
        const repo = review.task.repos.find((r) => r.repo === s.repo)
        id = s.repo ?? ''
        title = repo?.name ?? 'Fuera de los repositorios'
        subtitle = repo ? `${repo.branch} → ${repo.target ?? '¿?'}` : undefined
      } else {
        const turn = s.turn ?? -1
        const prompt = review.turns.find((t) => t.index === turn)?.prompt
        id = String(turn)
        title = turn < 0 ? 'Fuera de los turnos' : `Turno ${turn + 1}`
        subtitle = prompt ? `«${clip(cleanPrompt(prompt), 90)}»` : undefined
      }
      const group = found.get(id) ?? { title, subtitle, steps: [] }
      group.steps.push(s)
      found.set(id, group)
    }
    return [...found.entries()]
  }, [steps, filter, review.task, review.turns, review.storyline])

  const go = (index: number) => {
    setCurrent(Math.min(Math.max(index, 0), steps.length - 1))
    setComposing(null)
    setFocus(null)
  }
  // Los pasos que se muestran, en el orden de la lista (el del guion en una tarea).
  const sequence = groups.flatMap(([, group]) => group.steps)
  const position = sequence.findIndex((s) => s.index === current)
  // Siguiente (o anterior) paso de los que se muestran.
  const move = (direction: 1 | -1) => {
    const target = position < 0 ? sequence[0] : sequence[position + direction]
    if (target) go(target.index)
  }
  // Veredictos dados en esta visita, del más antiguo al último: lo que puede deshacer `u`.
  // Una idea da el veredicto a todos sus pasos de una vez, y se deshace igual.
  const given = useRef<string[][]>([])
  const giveVerdicts = (targets: ReviewStep[], verdict: Verdict) => {
    const next = targets.every((target) => target.verdict === verdict) ? null : verdict
    const keys = targets.map((target) => target.key)
    for (const target of targets) setVerdict.mutate({ key: target.key, hash: target.hash, verdict: next })
    given.current = given.current.map((group) => group.filter((key) => !keys.includes(key))).filter((group) => group.length > 0)
    if (next) given.current.push(keys)
    return next
  }
  /** Quita el último veredicto dado (o, si no hay, el del paso actual) y dice de qué paso era. */
  const undoVerdict = () => {
    while (given.current.length > 0) {
      const keys = given.current.pop() ?? []
      const targets = steps.filter((s) => keys.includes(s.key))
      for (const target of targets) setVerdict.mutate({ key: target.key, hash: target.hash, verdict: null })
      if (targets.length > 0) return targets[0].index
    }
    if (!step?.verdict) return null
    setVerdict.mutate({ key: step.key, hash: step.hash, verdict: null })
    return step.index
  }
  const decide = (target: ReviewStep, verdict: Verdict) => {
    const next = giveVerdicts([target], verdict)
    if (next === 'ok') {
      const from = sequence.findIndex((s) => s.index === target.index)
      const after = sequence.find((s, at) => at > from && !s.verdict)
      if (after) go(after.index)
    } else if (next === 'change' && !commentsByStep.get(target.key)) {
      // «Cambiar» sin decir qué no le sirve al agente: se abre la caja.
      setComposing(-1)
    }
  }

  // En la presentación, los avisos los lleva ella, que sabe en qué diapositiva se está.
  useAskNotices(review, current, (a, b) => a === b, go, !guided)

  // j / k para moverse; r, c y d para el veredicto, como en la revisión de código; u lo quita.
  // En la presentación manda la suya (← y →).
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (guided) return
      const target = event.target as HTMLElement
      if (event.metaKey || event.ctrlKey || target.closest('input, textarea, [role="dialog"]')) return
      const verdict = verdicts.find((v) => v.key === event.key)
      if (event.key === 'j') move(1)
      else if (event.key === 'k') move(-1)
      else if (verdict && step) decide(step, verdict.value)
      else if (event.key === undoKey) {
        const back = undoVerdict()
        if (back !== null) go(back)
      } else return
      event.preventDefault()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  })

  if (!step) {
    if (!review.task) {
      return (
        <EmptyState icon={<FileQuestion className="size-8" />} title="Esta sesión no tiene pasos que revisar">
          No hay cambios netos en ningún fichero.
        </EmptyState>
      )
    }
    // En una tarea se revisan commits: lo que aún no está en uno no aparece.
    return (
      <EmptyState icon={<FileQuestion className="size-8" />} title="Esta tarea aún no tiene cambios que revisar">
        <span className="flex flex-col items-center gap-3">
          <span>Se revisa lo que hay en commits en cada rama, contra la rama a la que se mergea. Lo que no está en un commit no cuenta.</span>
          {review.task.repos.map((repo) => (
            <span key={repo.repo} className="text-sm">
              <strong className="text-foreground">{repo.name ?? repo.repo}</strong>: <Mono>{repo.branch}</Mono>{' '}
              {repo.commits === 0 ? 'no tiene commits por encima de' : 'no cambia nada respecto a'} <Mono>{repo.target ?? '¿?'}</Mono>
              {repo.uncommitted.length > 0 && ` (${repo.uncommitted.length} ficheros sin commitear)`}
            </span>
          ))}
          <span className="flex flex-wrap justify-center gap-2">
            <Button variant="outline" onClick={() => refresh.mutate()} disabled={refresh.isPending}>
              <RefreshCw className={cn(refresh.isPending && 'animate-spin')} aria-hidden="true" /> Volver a buscar
            </Button>
            {onTaskSetup && (
              <Button variant="ghost" onClick={onTaskSetup}>
                Repositorios y destino
              </Button>
            )}
          </span>
        </span>
      </EmptyState>
    )
  }

  const narration = step.turn === null ? undefined : review.narrations[String(step.turn)]
  const note = narration?.step_notes[String(step.index)]
  const rationale = [...step.sources].reverse().find((s) => s.kind === 'agent' && s.rationale)?.rationale
  const external = step.sources.find((s) => s.kind === 'external')?.reason
  const stepComments = review.comments.filter((c) => c.step_key === step.key)
  // Una guía desfasada no señala líneas: pueden haberse movido.
  const anchored = step.guide && !step.guide.stale ? step.guide : null

  // El recorrido y la presentación: solos o como momentos de «Comprender». Solo, un
  // enlace a un paso lleva a la vista por pasos; dentro de «Comprender», a «Investigar».
  const openInSteps = (index: number) => {
    chooseMode('steps')
    go(index)
  }
  const walkView = (onStep: (index: number) => void = openInSteps) => <Walkthrough review={review} session={session} onStep={onStep} />
  // El flujo se fija al montarla; si se cambia dentro, ella misma se recoloca y avisa con onLane.
  const presentationView = (lane: number | null, onLane?: (lane: number | null) => void, inComprehend = false, step: number | null = null) => (
    <Presentation
      review={review}
      session={session}
      current={current}
      onCurrent={go}
      filter={filter}
      onFilter={setFilter}
      status={<ComprehensionBar comprehension={review.comprehension} policy={review.policy} filter={filter} onFilter={setFilter} compact />}
      overview={review.task && <TaskOverview task={review.task} session={session} onSetup={onTaskSetup} />}
      onDecide={giveVerdicts}
      onUndo={undoVerdict}
      onDetail={() => chooseMode('steps')}
      initialLane={lane}
      initialStep={step}
      onLane={onLane}
      inComprehend={inComprehend}
    />
  )

  return (
    <>
      {/* La revisión usa todo el ancho: el marco de la aplicación lo mira. */}
      <span data-wide hidden />
      <PageHeader
        title={
          review.task
            ? `${review.task.key}${taskTitle(review.task) ? ` · ${taskTitle(review.task)}` : ''}`
            : `${baseName(review.project) || 'Sesión'} · ${shortId(review.session)}`
        }
        description={
          <>
            {review.task ? `${review.task.repos.length} repositorios` : `${review.turns.length} turnos`} · {files} ficheros ·{' '}
            {steps.length} pasos ·{' '}
            <span className={cn('font-semibold', review.status === 'approved' && 'text-brand', review.status === 'changes_requested' && 'text-warn')}>
              {reviewStatusLabel[review.status]}
            </span>
          </>
        }
        actions={
          <div className="flex flex-wrap gap-2">
            <ToggleGroup
                type="single"
                value={view}
                onValueChange={(value) => {
                  if (!value) return
                  chooseMode(value as Mode)
                  releaseFocus()
                }}
                variant="outline"
                aria-label="Cómo revisar"
              >
                {canPresent && (
                  <ToggleGroupItem value="learn" className="min-h-11 px-3" title="La revisión en seis momentos: orientar, predecir, recorrer, investigar, comprobar y explicar">
                    Comprender
                  </ToggleGroupItem>
                )}
                {canPresent && (
                  <ToggleGroupItem value="presentation" className="min-h-11 px-3">
                    Presentación
                  </ToggleGroupItem>
                )}
                <ToggleGroupItem value="steps" className="min-h-11 px-3">
                  Pasos
                </ToggleGroupItem>
                <ToggleGroupItem value="walk" className="min-h-11 px-3" title="Un caso seguido por el código en el orden en que se ejecuta">
                  Recorrido
                </ToggleGroupItem>
              </ToggleGroup>
            {/* En la presentación, refrescar está en su barra. */}
            {!(review.task && review.storyline && mode === 'presentation') && (
              <RefreshButton onRefresh={() => refresh.mutateAsync()} refreshing={refresh.isPending} />
            )}
            <FeedbackDialog session={session} openComments={openComments.length} />
            <Button
              size="lg"
              variant={review.status === 'approved' ? 'default' : 'outline'}
              className={cn('min-h-11', review.status === 'approved' && 'bg-brand text-brand-foreground hover:bg-brand/90')}
              onClick={() => setStatus.mutate(review.status === 'approved' ? 'in_review' : 'approved')}
              disabled={Boolean(approveBlocker) && review.status !== 'approved'}
              title={approveBlocker}
            >
              <BadgeCheck aria-hidden="true" /> {review.status === 'approved' ? 'Aprobada · reabrir' : 'Aprobar'}
            </Button>
          </div>
        }
      />

      {review.task && !guided && <TaskOverview task={review.task} session={session} onSetup={onTaskSetup} />}

      {review.follow_ups.length > 0 && (
        <Panel className="flex flex-col gap-2 border-brand/40 bg-brand-soft/50">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <GitCompareArrows className="size-4 text-brand" aria-hidden="true" /> Hubo cambios después de tus comentarios
          </h2>
          <ul className="flex flex-col gap-1 text-sm">
            {review.follow_ups.map((follow) => (
              <li key={follow.session_id} className="flex flex-wrap items-center gap-x-2">
                {follow.same_session ? (
                  <span>Esta misma sesión siguió editando</span>
                ) : (
                  <Link to={`/sesiones/${shortId(follow.session_id)}`} className="font-semibold text-brand underline-offset-2 hover:underline">
                    Sesión {shortId(follow.session_id)}
                  </Link>
                )}
                <span className="text-muted-foreground">
                  · {follow.paths.map(baseName).join(', ')} · {dateTime(follow.last_at)}
                </span>
              </li>
            ))}
          </ul>
          <p className="text-xs text-muted-foreground">
            Revisa esa sesión para ver el arreglo, y marca aquí los comentarios como resueltos.
          </p>
        </Panel>
      )}

      {!guided && (
        <div className="flex flex-col gap-2">
          <ComprehensionBar comprehension={review.comprehension} policy={review.policy} filter={filter} onFilter={setFilter} />
          <div className="flex flex-wrap justify-between gap-2 text-[13px] text-muted-foreground">
            <span>
              <strong className="text-foreground">{decided}</strong> de {steps.length} pasos revisados
              {openComments.length > 0 && (
                <>
                  {' '}
                  · <strong className="text-warn">{openComments.length}</strong> comentarios abiertos
                </>
              )}
            </span>
            {unexplained > 0 && (
              <span>
                <strong className="text-warn">{unexplained}</strong>{review.task ? ' pasos con código que no escribió un agente' : ' pasos con líneas sin explicación'}
              </span>
            )}
          </div>
          <Progress value={(decided / steps.length) * 100} aria-label="Pasos revisados" className="h-2 [&>div]:bg-brand" />
        </div>
      )}

      {comprehending ? (
        <Comprehend
          review={review}
          session={session}
          walk={walkView}
          investigate={(lane, onLane, step) => presentationView(lane, onLane, true, step)}
          onStep={go}
        />
      ) : walking ? (
        walkView()
      ) : presenting ? (
        presentationView(null)
      ) : (
        <div className="flex flex-wrap items-start gap-5">
          <nav aria-label="Turnos y pasos" className="min-w-0 flex-[1_1_300px] lg:sticky lg:top-6">
            <ScrollArea className="rounded-2xl border bg-card lg:h-[calc(100svh-15rem)] [&_[data-radix-scroll-area-viewport]>div]:!block">
              <div className="flex flex-col gap-4 p-2">
                {groups.map(([id, group]) => {
                  return (
                    <section key={id} className="flex flex-col gap-1">
                      <h2 className="px-2.5 pt-2 text-[13px] leading-snug font-semibold text-muted-foreground">
                        {group.title}
                        {group.subtitle && <span className="block font-normal">{group.subtitle}</span>}
                      </h2>
                      <ol className="flex flex-col">
                        {group.steps.map((s) => {
                          const count = commentsByStep.get(s.key) ?? 0
                          return (
                            <li key={s.key}>
                              <button
                                type="button"
                                aria-current={s.index === current}
                                onClick={() => go(s.index)}
                                className={cn(
                                  'flex min-h-10 w-full items-center gap-2.5 rounded-lg px-2.5 text-left transition-colors',
                                  s.index === current ? 'bg-muted' : 'hover:bg-muted/60',
                                  s.triage.level === 'skip' && 'opacity-60',
                                )}
                                style={{ paddingLeft: `${10 + Math.min(s.depth, 4) * 12}px` }}
                              >
                                <span
                                  aria-hidden="true"
                                  className={cn(
                                    'size-2.5 shrink-0 rounded-full',
                                    s.verdict
                                      ? verdictDot[s.verdict]
                                      : isUnexplained(s)
                                        ? 'border-2 border-warn-strong'
                                        : 'border-2 border-muted-foreground/60',
                                  )}
                                />
                                <span className="truncate font-mono text-[13px]" style={{ boxShadow: `inset 0 -2px 0 ${classColor(classOf(s), 0.55)}` }}>
                                  {s.symbol ?? baseName(s.path)}
                                </span>
                                <LevelMark level={s.triage.level} />
                                {count > 0 && (
                                  <span className="flex shrink-0 items-center gap-0.5 text-[11px] text-warn" aria-label={`${count} comentarios abiertos`}>
                                    <MessageSquare className="size-3" aria-hidden="true" />
                                    {count}
                                  </span>
                                )}
                                <span className="ml-auto shrink-0 font-mono text-[11px] text-muted-foreground">
                                  +{s.added}
                                  {s.removed > 0 && ` −${s.removed}`}
                                </span>
                              </button>
                            </li>
                          )
                        })}
                      </ol>
                    </section>
                  )
                })}
              </div>
            </ScrollArea>
            <p className="mt-2 px-1 text-xs text-muted-foreground">
              <kbd className="font-mono">j</kbd>/<kbd className="font-mono">k</kbd> moverse · <kbd className="font-mono">r</kbd> bien ·{' '}
              <kbd className="font-mono">c</kbd> cambiar · <kbd className="font-mono">d</kbd> deshacer
            </p>
          </nav>

          <article aria-label="Paso seleccionado" className="flex min-w-0 flex-[999_1_520px] flex-col gap-4">
            {!review.task && step.turn !== null && <CoveragePanel review={review} session={session} turn={step.turn} onStep={go} />}
            {narration?.summary && (
              <Panel className="flex flex-col gap-2 border-brand/30 bg-brand-soft/50">
                <h2 className="flex items-center gap-2 text-[13px] font-semibold text-accent-foreground">
                  <Sparkles className="size-4" aria-hidden="true" /> Turno {(step.turn ?? 0) + 1} según {narration.model.replace(/^[^:]+:/, '')}
                  {narration.stale && <span className="font-normal text-warn">· desfasado</span>}
                </h2>
                <p className="text-sm leading-relaxed">{narration.summary}</p>
                {narration.risks.length > 0 && (
                  <ul className="flex flex-col gap-1 text-sm">
                    {narration.risks.map(([riskStep, risk]) => (
                      <li key={risk} className="flex gap-2 text-warn">
                        <CircleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                        <span>
                          {riskStep !== null && <>Paso {riskStep + 1}: </>}
                          {risk}
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
              </Panel>
            )}

            <Panel className="flex flex-col gap-2.5">
              <div className="flex flex-wrap items-center gap-2 text-[13px] text-muted-foreground">
                <span>
                  Paso {position >= 0 ? position + 1 : step.index + 1} de {position >= 0 ? sequence.length : steps.length}
                </span>
                <span>·</span>
                <ClassMark step={step} steps={review.steps} />
                <Mono>{step.display_path}</Mono>
                <Button
                  variant="ghost"
                  size="sm"
                  className="ml-auto h-8"
                  onClick={() => open.mutate({ path: step.path, line: step.line })}
                >
                  Abrir en el editor <ArrowUpRight aria-hidden="true" />
                </Button>
              </div>
              <h2 className="font-mono text-xl font-medium">{step.symbol ?? baseName(step.path)}</h2>
              <TriageChips triage={step.triage} policy={review.policy} task={Boolean(review.task)} />
              {note && (
                <p className="text-[15px] leading-relaxed">
                  <span className="font-semibold">Nota del modelo:</span> {note}
                </p>
              )}
              {rationale && (
                <blockquote className="rounded-lg bg-muted px-3.5 py-2.5 text-sm leading-relaxed whitespace-pre-line">
                  {clip(rationale, 900)}
                </blockquote>
              )}
              {step.calls.length > 0 && (
                <p className="text-[13px] text-muted-foreground">
                  Llama a{' '}
                  {step.calls.map((call, index) => (
                    <span key={call}>
                      {index > 0 && ', '}
                      <button type="button" className="font-mono text-brand underline-offset-2 hover:underline" onClick={() => go(call)}>
                        {steps[call]?.symbol ?? `paso ${call + 1}`}
                      </button>
                    </span>
                  ))}
                </p>
              )}
            </Panel>

            <DeclaredPanel entries={step.declared} />
            <GuidePanel review={review} session={session} step={step} focus={focus} onFocus={setFocus} />

            <StepDiff
              key={step.key}
              step={step}
              comments={stepComments}
              hints={review.hints}
              session={session}
              model={review.ask_model}
              composing={composing}
              onCompose={setComposing}
              stops={anchored?.walkthrough.map((stop) => stop.lines)}
              focus={anchored ? focus : null}
            />
            {isUnexplained(step) && (
              <p className="-mt-2 rounded-xl bg-warn-soft/60 px-5 py-3 text-[13px] text-warn">
                {external ?? 'Hay líneas que cambiaron fuera de las ediciones del agente'}: no tienen explicación.
              </p>
            )}

            <div className="flex flex-wrap gap-2" role="group" aria-label="Veredicto del paso">
              {verdicts.map(({ value, label, icon: Icon, active, key }) => (
                <Button
                  key={value}
                  size="lg"
                  variant={step.verdict === value ? 'default' : 'outline'}
                  className={cn('min-h-11', step.verdict === value && active)}
                  aria-pressed={step.verdict === value}
                  onClick={() => decide(step, value)}
                >
                  <Icon aria-hidden="true" /> {label} <kbd className="font-mono text-xs opacity-60">{key}</kbd>
                </Button>
              ))}
              <Button variant="ghost" size="lg" className="min-h-11" onClick={() => setComposing(composing === -1 ? null : -1)}>
                <MessageSquarePlus aria-hidden="true" /> Comentar el paso
              </Button>
              <span className="ml-auto flex gap-2">
                <Button variant="outline" size="lg" className="min-h-11" onClick={() => move(-1)} disabled={position <= 0} aria-label="Paso anterior">
                  <ArrowUp aria-hidden="true" />
                </Button>
                <Button
                  variant="outline"
                  size="lg"
                  className="min-h-11"
                  onClick={() => move(1)}
                  disabled={position < 0 || position >= sequence.length - 1}
                  aria-label="Paso siguiente"
                >
                  <ArrowDown aria-hidden="true" />
                </Button>
              </span>
            </div>
            <p className="-mt-2 text-xs text-muted-foreground">
              Selecciona líneas del diff (clic, y mayúsculas+clic para un rango) para preguntar sobre ellas o comentarlas.
              {' '}<kbd className="font-mono">{undoKey}</kbd> quita el último veredicto.
              {step.symbol && (
                <>
                  {' '}
                  ·{' '}
                  <Link
                    to={`/simbolo?path=${encodeURIComponent(step.path)}&name=${encodeURIComponent(step.symbol)}`}
                    className="text-brand underline-offset-2 hover:underline"
                  >
                    Historia del símbolo
                  </Link>
                  {' '}·{' '}
                  <UnderstandLinks path={step.path} symbol={step.symbol} />
                </>
              )}
            </p>

            <PriorContext session={session} step={step.index} />
            <EvidencePanel evidence={step.evidence} path={step.path} />
            <ImpactPanel session={session} step={step} />
            <AskPanel session={session} step={step} questions={review.questions} asking={review.asking} model={review.ask_model} problem={review.ask_problem} thinking={review.ask_thinking} task={Boolean(review.task)} />
            <p className="text-xs text-muted-foreground">Empezó {dateTime(review.turns[0]?.started_at)}</p>
          </article>
        </div>
      )}
    </>
  )
}
