import { ArrowRight, X } from 'lucide-react'
import { motion, useReducedMotion } from 'motion/react'
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react'

import { stepName } from '@/components/review/trail'
import type { ReviewResult, Storyline } from '@/lib/api'
import { type ChapterLink, linkOf, linkSummary } from '@/lib/chapter-links'
import { type FlowEdge, layoutFlow, mapChapters, NODE_HEIGHT, NODE_WIDTH, type PlacedEdge } from '@/lib/flow-layout'
import { callsOf } from '@/lib/flows'
import { cn } from '@/lib/utils'

const kinds: Record<string, string> = {
  entry: 'Entrada',
  logic: 'Lógica',
  data: 'Datos',
  effect: 'Efecto',
  integration: 'Integración',
  config: 'Configuración',
}

/** Lo que dice una flecha que nadie explica. */
const UNEXPLAINED = 'El agente no dice cómo se pasa'

/** Cuántas llamadas se enseñan antes de «ver todas». */
const SHOWN_CALLS = 6

/** Cómo pasa la ejecución de un capítulo a otro, para ver el conjunto antes de entrar al código. */
export function FlowMap({
  review,
  story,
  reposOf,
  onChapter,
  stepLink,
}: {
  review: ReviewResult
  story: Storyline
  reposOf: (chapter: number) => string[]
  onChapter: (chapter: number) => void
  /** El enlace a un paso, como en el resto de la portada. */
  stepLink: (step: number) => ReactNode
}) {
  // Lo que sostiene cada flecha en el código: sus llamadas, o el camino entre los dos capítulos.
  const links = useMemo(() => {
    const calls = callsOf(review.steps)
    return story.flow.map((edge) => linkOf(review.steps, story, edge.from, edge.to, edge.label, calls))
  }, [review.steps, story])
  const edges = useMemo(
    () =>
      story.flow.map((edge, index): FlowEdge => {
        const said = edge.label.trim()
        const summary = linkSummary(review.steps, links[index], stepName)
        return {
          from: edge.from,
          to: edge.to,
          // Sin etiqueta del agente, la llamada hace de etiqueta; sin ninguna de las dos, se avisa.
          label: said || summary || UNEXPLAINED,
          evidence: said ? summary : '',
          unexplained: !said && !summary,
          index,
        }
      }),
    [story.flow, review.steps, links],
  )
  const layout = useMemo(() => layoutFlow(mapChapters(story), edges), [story, edges])
  const [open, setOpen] = useState<number | null>(null)
  const still = useReducedMotion()
  // Por capas: primero lo de arriba, luego lo que cuelga de ello.
  const delayOf = (y: number) => (still ? 0 : Math.min(y / 400, 1.2))
  const crosses = (edge: PlacedEdge) => {
    const [from, to] = [reposOf(edge.from), reposOf(edge.to)]
    return from.length > 0 && to.length > 0 && !from.some((repo) => to.includes(repo))
  }
  const manyRepos = new Set(story.chapters.flatMap((_, index) => reposOf(index))).size > 1
  const anyCross = layout.edges.some(crosses)
  const anyBack = layout.edges.some((edge) => edge.back)
  const anyUnexplained = layout.edges.some((edge) => edge.unexplained)
  const toggle = (index: number | undefined) => index !== undefined && setOpen((current) => (current === index ? null : index))
  const chosen = open !== null ? story.flow[open] : undefined

  return (
    <div className="flex flex-col gap-3">
      <div className="overflow-x-auto pb-1">
        <div className="relative mx-auto" style={{ width: layout.width, height: layout.height }}>
          <svg aria-hidden="true" className="absolute inset-0 overflow-visible" width={layout.width} height={layout.height}>
            <defs>
              <marker id="flow-arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="8" markerHeight="8" orient="auto">
                <path d="M 0 0 L 8 4 L 0 8 z" fill="var(--muted-foreground)" />
              </marker>
              <marker id="flow-arrow-cross" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="8" markerHeight="8" orient="auto">
                <path d="M 0 0 L 8 4 L 0 8 z" fill="var(--brand)" />
              </marker>
              <marker id="flow-arrow-warn" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="8" markerHeight="8" orient="auto">
                <path d="M 0 0 L 8 4 L 0 8 z" fill="var(--warn)" />
              </marker>
            </defs>
            {layout.edges.map((edge) => {
              const lit = crosses(edge) || edge.index === open
              return (
                <motion.path
                  key={`${edge.from}-${edge.to}-${edge.index}`}
                  initial={still ? false : { pathLength: 0, opacity: 0 }}
                  animate={{ pathLength: 1, opacity: 1 }}
                  transition={{ duration: 0.6, ease: 'easeOut', delay: 0.15 + delayOf(0) }}
                  d={edge.path}
                  fill="none"
                  stroke={edge.unexplained ? 'var(--warn)' : lit ? 'var(--brand)' : 'var(--muted-foreground)'}
                  strokeWidth={lit ? 2.5 : 1.5}
                  strokeDasharray={edge.back ? '5 4' : undefined}
                  markerEnd={edge.unexplained ? 'url(#flow-arrow-warn)' : lit ? 'url(#flow-arrow-cross)' : 'url(#flow-arrow)'}
                />
              )
            })}
          </svg>

          {layout.labels.map((label) => (
            <button
              type="button"
              key={`${label.edge.from}-${label.edge.to}-${label.edge.index}`}
              onClick={() => toggle(label.edge.index)}
              aria-expanded={label.edge.index === open}
              className={cn(
                'absolute flex -translate-x-1/2 flex-col items-center rounded-md bg-background px-1.5 text-center font-mono text-xs leading-[18px] text-muted-foreground hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                crosses(label.edge) && 'text-accent-foreground',
                label.edge.index === open && 'text-foreground ring-1 ring-brand',
              )}
              // Del ancho del capítulo: la de la primera columna no se sale del mapa.
              style={{ left: label.x, top: label.y, width: NODE_WIDTH }}
            >
              <span className={cn('w-full underline decoration-dotted underline-offset-2', label.tall ? 'line-clamp-3' : 'line-clamp-2', label.edge.unexplained && 'text-warn')}>
                {label.edge.back && `↩ a ${story.chapters[label.edge.to]?.title}: `}
                {label.showFrom && `${story.chapters[label.edge.from]?.title}: `}
                {label.text}
              </span>
              {label.edge.evidence && <span className="w-full truncate text-[11px] text-brand">{label.edge.evidence}</span>}
            </button>
          ))}

          {layout.looseY !== null && layout.edges.length > 0 && (
            <p className="absolute inset-x-0 text-center text-xs text-muted-foreground" style={{ top: layout.looseY - 26 }}>
              Sin conexión contada con el resto
            </p>
          )}

          {layout.nodes.map(({ chapter: index, x, y }) => {
            const chapter = story.chapters[index]
            const done = chapter.steps.filter((step) => review.steps[step]?.verdict).length
            const finished = chapter.steps.length > 0 && done === chapter.steps.length
            const kind = chapter.kind ? kinds[chapter.kind] : undefined
            const repos = manyRepos ? reposOf(index) : []
            const touched = chosen !== undefined && (chosen.from === index || chosen.to === index)
            return (
              <motion.button
                key={index}
                initial={{ opacity: 0, scale: 0.96 }}
                animate={{ opacity: 1, scale: 1 }}
                transition={{ type: 'spring', stiffness: 380, damping: 30, delay: delayOf(y) }}
                type="button"
                onClick={() => onChapter(index)}
                title={chapter.intent || chapter.title}
                className={cn(
                  'absolute flex flex-col justify-between gap-1 rounded-xl border bg-card px-3 py-2 text-left transition-colors hover:border-brand focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                  finished && 'border-brand',
                  chapter.unnarrated && 'border-warn',
                  touched && 'border-brand ring-1 ring-brand',
                )}
                style={{ left: x, top: y, width: NODE_WIDTH, height: NODE_HEIGHT }}
              >
                {(kind || repos.length > 0) && (
                  <span className="truncate text-xs text-muted-foreground">{[kind, repos.join(' → ')].filter(Boolean).join(' · ')}</span>
                )}
                <span className={cn('line-clamp-2 text-sm leading-tight font-semibold', chapter.unnarrated && 'text-warn')}>{chapter.title}</span>
                <span className="text-xs text-muted-foreground">
                  {done}/{chapter.steps.length} pasos
                </span>
              </motion.button>
            )
          })}
        </div>
      </div>

      {open !== null && chosen && (
        <EdgeDetail
          key={open}
          story={story}
          edge={chosen}
          link={links[open]}
          stepLink={stepLink}
          chapterOf={(step) => story.chapters.findIndex((chapter) => chapter.steps.includes(step))}
          onClose={() => setOpen(null)}
        />
      )}

      <p className="text-xs text-muted-foreground">
        Pulsa una flecha para ver qué la une en el código. En azul, la llamada que la sostiene.{' '}
        {anyUnexplained && 'Las naranjas no las explica ni el agente ni ninguna llamada. '}
        {anyCross && 'Las flechas en color cruzan de un repositorio a otro. '}
        {anyBack && 'Las discontinuas vuelven a un capítulo anterior.'}
      </p>
    </div>
  )
}

/** Lo que une dos capítulos: lo que dice el agente y las llamadas o el camino del código, paso a paso. */
function EdgeDetail({
  story,
  edge,
  link,
  stepLink,
  chapterOf,
  onClose,
}: {
  story: Storyline
  edge: Storyline['flow'][number]
  link: ChapterLink
  stepLink: (step: number) => ReactNode
  chapterOf: (step: number) => number
  onClose: () => void
}) {
  const [all, setAll] = useState(false)
  // El mapa puede ser alto: al abrirlo, que se vea sin buscarlo.
  const panel = useRef<HTMLElement>(null)
  useEffect(() => {
    panel.current?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  }, [])
  const from = story.chapters[edge.from]?.title
  const to = story.chapters[edge.to]?.title
  const said = edge.label.trim()
  const shown = all ? link.calls : link.calls.slice(0, SHOWN_CALLS)
  return (
    <section ref={panel} aria-label={`De «${from}» a «${to}»`} className="flex flex-col gap-3 rounded-xl border bg-card p-4 text-sm">
      <header className="flex items-start justify-between gap-3">
        <h4 className="font-semibold">
          De «{from}» a «{to}»
        </h4>
        <button type="button" onClick={onClose} aria-label="Cerrar" className="rounded-md p-1 text-muted-foreground hover:text-foreground">
          <X aria-hidden="true" className="size-4" />
        </button>
      </header>

      <p className={cn('leading-relaxed', !said && 'text-warn')}>
        {said ? (
          <>
            <span className="text-muted-foreground">El agente dice: </span>
            {said}
          </>
        ) : (
          'El agente no dice cómo se pasa de un capítulo a otro.'
        )}
      </p>

      {link.calls.length > 0 && (
        <div className="flex flex-col gap-2">
          <p className="text-muted-foreground">
            {link.reverse
              ? `Las llamadas van al revés: «${to}» llama a «${from}» (${link.calls.length}). Suele pasar con la configuración o con un oyente que se registra.`
              : `Las llamadas que la sostienen (${link.calls.length}):`}
          </p>
          <ul className="flex flex-col gap-1.5">
            {shown.map(([caller, called]) => (
              <li key={`${caller}-${called}`} className="flex flex-wrap items-center gap-1.5">
                {stepLink(caller)}
                <ArrowRight aria-hidden="true" className="size-3.5 text-muted-foreground" />
                <span className="sr-only">llama a</span>
                {stepLink(called)}
              </li>
            ))}
          </ul>
          {link.calls.length > SHOWN_CALLS && (
            <button type="button" onClick={() => setAll((value) => !value)} className="self-start text-xs text-muted-foreground underline-offset-2 hover:underline">
              {all ? 'Ver menos' : `Ver las ${link.calls.length}`}
            </button>
          )}
        </div>
      )}

      {link.path && (
        <div className="flex flex-col gap-2">
          <p className="text-muted-foreground">No hay llamadas directas entre los dos. Este es el camino más corto, paso a paso:</p>
          <ol className="flex flex-col gap-1.5">
            {link.path.map((step, index) => {
              const chapter = chapterOf(step)
              const between = chapter !== edge.from && chapter !== edge.to
              return (
                <li key={step} className="flex flex-wrap items-center gap-1.5">
                  <span className="w-5 text-right text-xs text-muted-foreground tabular-nums">{index + 1}.</span>
                  {stepLink(step)}
                  {between && <span className="text-xs text-muted-foreground">de «{chapter >= 0 ? story.chapters[chapter]?.title : 'fuera del guion'}»</span>}
                </li>
              )
            })}
          </ol>
        </div>
      )}

      {link.calls.length === 0 && !link.path && (
        <p className={cn('leading-relaxed', said ? 'text-muted-foreground' : 'text-warn')}>
          No hay llamadas entre sus pasos: puede pasar por algo que no es una llamada (un evento, la base de datos, el framework)
          {said ? ', y solo lo cuenta el agente.' : '. Pregúntalo o búscalo en el código.'}
        </p>
      )}
    </section>
  )
}
