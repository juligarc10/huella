import { ArrowRight, Bug, Database, Hammer, Settings2, Shuffle, Sparkles, Target } from 'lucide-react'
import type { ReactNode } from 'react'

import type { Storyline, TaskKind } from '@/lib/api'

const kinds: Record<TaskKind, { label: string; icon: ReactNode }> = {
  bugfix: { label: 'Un arreglo', icon: <Bug className="size-4" aria-hidden="true" /> },
  feature: { label: 'Una funcionalidad', icon: <Sparkles className="size-4" aria-hidden="true" /> },
  refactor: { label: 'Un refactor', icon: <Shuffle className="size-4" aria-hidden="true" /> },
  config: { label: 'Configuración o dependencias', icon: <Settings2 className="size-4" aria-hidden="true" /> },
  migration: { label: 'Una migración de datos', icon: <Database className="size-4" aria-hidden="true" /> },
  other: { label: 'Otro tipo de cambio', icon: <Hammer className="size-4" aria-hidden="true" /> },
}

/** Objetivos que se enseñan al empezar: las preguntas de los capítulos (sin los de tests). */
const OBJECTIVES = 5

/**
 * «Al terminar sabrás responder…»: decir al empezar qué se va a aprender
 * orienta la atención mientras se lee. Son las preguntas que el guion espera
 * que sepas responder al acabar cada capítulo.
 */
export function Objectives({ story }: { story: Storyline }) {
  const questions = story.chapters
    .filter((chapter) => chapter.kind !== 'test')
    .flatMap((chapter) => chapter.questions)
    .filter((question) => question.trim())
  if (questions.length === 0) return null
  return (
    <section className="flex flex-col gap-2 rounded-2xl border border-brand/30 bg-brand-soft/30 px-5 py-4" aria-label="Al terminar sabrás responder">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <Target className="size-4 text-brand" aria-hidden="true" /> Al terminar sabrás responder
      </h3>
      <ol className="flex list-decimal flex-col gap-1 pl-5 text-[15px] leading-relaxed marker:text-muted-foreground">
        {questions.slice(0, OBJECTIVES).map((question) => (
          <li key={question}>{question}</li>
        ))}
      </ol>
      {questions.length > OBJECTIVES && <p className="text-xs text-muted-foreground">Y {questions.length - OBJECTIVES} más, en sus capítulos.</p>}
    </section>
  )
}

/** El tipo de tarea, como etiqueta. */
export function TaskKindChip({ kind }: { kind: TaskKind }) {
  const view = kinds[kind]
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full bg-brand-soft px-2.5 py-0.5 text-[13px] font-medium text-accent-foreground">
      {view.icon} {view.label}
    </span>
  )
}

function Part({ title, text, children }: { title: string; text?: string; children?: ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-xl border bg-card px-4 py-3">
      <h4 className="text-[12px] font-semibold tracking-wider text-muted-foreground uppercase">{title}</h4>
      {children ?? (
        <p className={text?.trim() ? 'text-[15px] leading-relaxed' : 'text-sm text-muted-foreground italic'}>
          {text?.trim() ? text : 'El agente no lo contó: búscalo en el código o pregúntalo.'}
        </p>
      )}
    </div>
  )
}

/**
 * En la portada, lo propio del tipo de tarea, en el orden en que se entiende:
 * un arreglo va del síntoma a la causa y a la prueba; un refactor, de lo que no
 * cambia a lo que se movió; una migración, de los datos a cómo deshacerla.
 */
export function TaskTemplate({ story, stepLink }: { story: Storyline; stepLink: (step: number) => ReactNode }) {
  const { kind, template } = story
  if (kind === 'bugfix') {
    return (
      <section className="flex flex-col gap-2" aria-label="El arreglo, paso a paso">
        <div className="grid gap-2 md:grid-cols-[1fr_auto_1fr_auto_1fr] md:items-stretch">
          <Part title="El síntoma" text={template.symptom} />
          <ArrowRight className="hidden size-4 self-center text-muted-foreground md:block" aria-hidden="true" />
          <Part title="La causa de verdad" text={template.root_cause} />
          <ArrowRight className="hidden size-4 self-center text-muted-foreground md:block" aria-hidden="true" />
          <Part title="El arreglo" text={story.solution} />
        </div>
        <div className="grid gap-2 md:grid-cols-2">
          <Part title="El test que lo reproduce">
            {template.reproduction !== null ? (
              <p className="flex flex-wrap items-center gap-2 text-sm">Falla sin el arreglo: {stepLink(template.reproduction)}</p>
            ) : (
              <p className="text-sm text-warn">No hay un test que lo reproduzca: comprueba a mano que el fallo no vuelve.</p>
            )}
          </Part>
          <Part title="Dónde más podría pasar" text={template.elsewhere} />
        </div>
      </section>
    )
  }
  if (kind === 'refactor') {
    return (
      <section className="flex flex-col gap-2" aria-label="El refactor">
        <Part title="Lo que no cambia" text={template.invariant} />
        {template.moves.length > 0 && (
          <div className="overflow-x-auto rounded-xl border bg-card">
            <table className="w-full text-sm">
              <caption className="px-4 pt-3 text-left text-[12px] font-semibold tracking-wider text-muted-foreground uppercase">
                Lo que se movió o renombró
              </caption>
              <thead className="text-left text-xs text-muted-foreground">
                <tr>
                  <th className="px-4 py-2 font-medium">Antes</th>
                  <th className="px-4 py-2 font-medium">Ahora</th>
                  <th className="px-4 py-2 font-medium">Por qué</th>
                </tr>
              </thead>
              <tbody className="divide-y">
                {template.moves.map((move) => (
                  <tr key={`${move.from}>${move.to}`}>
                    <td className="px-4 py-2 font-mono text-xs">{move.from}</td>
                    <td className="px-4 py-2 font-mono text-xs">{move.to}</td>
                    <td className="px-4 py-2">{move.why}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    )
  }
  if (kind === 'migration' || kind === 'config') {
    return (
      <section className="grid gap-2 md:grid-cols-2" aria-label={kinds[kind].label}>
        {kind === 'migration' && <Part title="Qué datos toca" text={template.data} />}
        <Part title="Cómo se deshace" text={template.rollback} />
      </section>
    )
  }
  return null
}
