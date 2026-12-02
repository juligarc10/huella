import { Loader2, MessageSquareText } from 'lucide-react'
import { useState } from 'react'

import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import type { ReviewResult, Storyline } from '@/lib/api'
import { useAsk, useSaveExplanation } from '@/lib/queries'

/**
 * Explicarlo con tus palabras (la técnica de Feynman): escribir en dos o tres
 * frases qué hace el cambio y por qué es la mejor prueba de haberlo entendido.
 * Después se enseña al lado de cómo lo contó el agente, para comparar: lo que
 * falta en la tuya es lo que conviene volver a mirar.
 */
/** Cómo empieza la pregunta con la que el modelo contrasta tu explicación: así se reconoce su respuesta. */
const CONTRAST = 'Esta es mi explicación del cambio, con mis palabras: «'

export function TeachBackPanel({ review, story, session }: { review: ReviewResult; story: Storyline; session: string }) {
  const teach = review.teach_back
  const save = useSaveExplanation(session)
  const ask = useAsk(session)
  const saved = teach?.explanation
  const [text, setText] = useState(saved?.text ?? '')
  const [skipping, setSkipping] = useState(false)
  const [reason, setReason] = useState('')
  // La respuesta se enseña aquí mismo, no solo en «Preguntar»: es donde se ha pedido.
  const contrasting = review.asking.find((pending) => pending.step === null && pending.question.startsWith(CONTRAST))
  const contrast = review.questions
    .filter((question) => question.step_key === null && question.question.startsWith(CONTRAST))
    .reduce<(typeof review.questions)[number] | null>((latest, question) => (!latest || question.id > latest.id ? question : latest), null)
  if (!teach || teach.policy === 'off') return null
  const told = [story.summary, story.solution].filter((part) => part.trim()).join(' ')
  return (
    <section className="flex flex-col gap-3 rounded-2xl border border-brand/40 bg-card px-5 py-4" aria-label="Explícalo con tus palabras">
      <h3 className="flex flex-wrap items-center gap-2 text-sm font-semibold">
        <MessageSquareText className="size-4 text-brand" aria-hidden="true" /> Explícalo con tus palabras
        {teach.required && !saved && <span className="rounded-full bg-warn-soft px-2 py-0.5 text-xs font-medium text-warn">Hace falta para aprobar</span>}
      </h3>
      <p className="max-w-prose text-sm text-muted-foreground">
        En dos o tres frases, como se lo contarías a alguien del equipo: qué hace el cambio, por qué así y qué podría fallar. Si te
        cuesta escribirlo, es la parte que no está clara.
      </p>
      <Textarea value={text} onChange={(event) => setText(event.target.value)} rows={4} placeholder="Este cambio…" aria-label="Tu explicación" />
      <div className="flex flex-wrap items-center gap-2">
        <Button onClick={() => save.mutate({ text })} disabled={!text.trim() || save.isPending}>
          {saved && !saved.skipped ? 'Guardar de nuevo' : 'Guardar'}
        </Button>
        {!skipping ? (
          <Button variant="ghost" onClick={() => setSkipping(true)}>
            Saltármelo
          </Button>
        ) : (
          <span className="flex flex-1 flex-wrap items-center gap-2">
            <input
              value={reason}
              onChange={(event) => setReason(event.target.value)}
              placeholder="Por qué (un cambio trivial, ya lo conozco…)"
              aria-label="Por qué te lo saltas"
              className="min-w-56 flex-1 rounded-md border bg-transparent px-2 py-1.5 text-sm"
            />
            <Button variant="outline" onClick={() => save.mutate({ text: '', skipped: reason })} disabled={!reason.trim() || save.isPending}>
              Saltar
            </Button>
          </span>
        )}
        {saved?.skipped && <span className="text-xs text-muted-foreground">Te lo saltaste: {saved.skipped}</span>}
      </div>
      {saved && !saved.skipped && told && (
        <div className="grid gap-px overflow-hidden rounded-xl border bg-border md:grid-cols-2">
          <div className="flex flex-col gap-1 bg-card p-4">
            <h4 className="text-[12px] font-semibold tracking-wider text-muted-foreground uppercase">Tu explicación</h4>
            <p className="text-sm leading-relaxed whitespace-pre-line">{saved.text}</p>
          </div>
          <div className="flex flex-col gap-1 bg-brand-soft/40 p-4">
            <h4 className="text-[12px] font-semibold tracking-wider text-muted-foreground uppercase">Así lo contó el agente</h4>
            <p className="text-sm leading-relaxed">{told}</p>
          </div>
          <div className="flex flex-wrap items-center gap-2 bg-card px-4 py-2 text-xs text-muted-foreground md:col-span-2">
            <span className="min-w-0 flex-1">
              ¿Coinciden en lo esencial? Si algo de la del agente no está en la tuya, o te sorprende, vuelve a ese capítulo antes de aprobar.
            </span>
            <Button
              size="sm"
              variant="outline"
              disabled={Boolean(review.ask_problem) || ask.isPending}
              title={review.ask_problem ?? 'El modelo revisor la compara con el guion y el código'}
              onClick={() =>
                ask.mutate({
                  step: null,
                  question:
                    `${CONTRAST}${saved.text}». Compárala con el guion y el código: ` +
                    'qué cubre bien, qué le falta de lo esencial y si algo es incorrecto. Sé breve y concreto.',
                })
              }
            >
              {contrast ? 'Que la vuelva a contrastar' : 'Que la contraste el modelo'}
            </Button>
          </div>
          {(contrasting || contrast) && (
            <div className="flex flex-col gap-1 bg-card px-4 py-3 md:col-span-2" aria-live="polite">
              <h4 className="text-[12px] font-semibold tracking-wider text-muted-foreground uppercase">Lo que dice el modelo</h4>
              {contrasting && !contrasting.error && (
                <p className="flex items-center gap-2 text-sm text-muted-foreground">
                  <Loader2 className="size-4 animate-spin text-brand" aria-hidden="true" /> La está contrastando con el guion y el código…
                </p>
              )}
              {contrasting?.error && <p className="text-sm text-destructive">{contrasting.error}</p>}
              {contrast && !(contrasting && !contrasting.error) && (
                <>
                  <p className="text-sm leading-relaxed whitespace-pre-line">{contrast.answer}</p>
                  {!contrast.question.includes(saved.text) && (
                    <p className="text-xs text-muted-foreground">Es sobre tu explicación anterior: vuelve a pedirla si quieres que mire la de ahora.</p>
                  )}
                </>
              )}
            </div>
          )}
        </div>
      )}
    </section>
  )
}
