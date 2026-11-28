import { CircleHelp, Lightbulb } from 'lucide-react'

import { Button } from '@/components/ui/button'
import type { ReviewStep, Understanding } from '@/lib/api'
import { useUnderstanding } from '@/lib/queries'
import { cn } from '@/lib/utils'

/**
 * «Lo entiendo» y «Tengo dudas», aparte del veredicto: se puede aprobar algo
 * que no se entiende del todo, y conviene saberlo. Decir que tienes dudas abre
 * la pregunta: es el momento de resolverla, no al final.
 */
export function UnderstandButtons({
  session,
  steps,
  onDoubt,
}: {
  session: string
  steps: ReviewStep[]
  onDoubt: () => void
}) {
  const mark = useUnderstanding(session)
  if (steps.length === 0) return null
  const all = (state: Understanding) => steps.every((step) => step.understanding === state)
  const set = (state: Understanding) => {
    // Pulsarlo otra vez lo quita.
    const next = all(state) ? null : state
    for (const step of steps) mark.mutate({ step: step.index, state: next })
    if (next === 'doubt') onDoubt()
  }
  return (
    <div className="flex gap-1" role="group" aria-label="Si lo entiendes">
      <Button
        variant="ghost"
        size="sm"
        className={cn('h-9', all('clear') && 'bg-brand-soft text-accent-foreground')}
        aria-pressed={all('clear')}
        onClick={() => set('clear')}
        title="Lo entiendes: sabrías explicarlo"
      >
        <Lightbulb aria-hidden="true" /> Lo entiendo
      </Button>
      <Button
        variant="ghost"
        size="sm"
        className={cn('h-9', all('doubt') && 'bg-warn-soft text-warn')}
        aria-pressed={all('doubt')}
        onClick={() => set('doubt')}
        title="Tienes dudas: se abre la pregunta para resolverlas ahora"
      >
        <CircleHelp aria-hidden="true" /> Tengo dudas
      </Button>
    </div>
  )
}
