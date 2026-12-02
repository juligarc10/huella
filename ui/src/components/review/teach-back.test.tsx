import { screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'

import type { ReviewResult } from '@/lib/api'
import { review, storyline } from '@/test/fixtures'
import { renderWithQueries } from '@/test/render'

import { TeachBackPanel } from './teach-back'

const MINE = 'Crea el pedido y lo guarda.'
const asked = (text: string) => `Esta es mi explicación del cambio, con mis palabras: «${text}». Compárala con el guion y el código.`

function panel(partial: Partial<ReviewResult>) {
  const story = storyline({ summary: 'Crea pedidos.', solution: 'Un servicio nuevo.' })
  const data = review({
    teach_back: { policy: 'optional', required: false, explanation: { text: MINE, skipped: null, at: '2026-12-03T10:00:00Z' } },
    storyline: story,
    ...partial,
  })
  return renderWithQueries(<TeachBackPanel review={data} story={story} session="task:TEST-1" />)
}

// Punto 8: «Que la contraste el modelo» respondía en «Preguntar», en otra vista.
describe('TeachBackPanel', () => {
  it('mientras el modelo contrasta tu explicación, lo dice aquí', () => {
    panel({ asking: [{ question: asked(MINE), step: null, error: null }] })
    expect(screen.getByText(/La está contrastando/)).toBeInTheDocument()
  })

  it('enseña su respuesta en el propio panel', () => {
    panel({ questions: [{ id: 1, step_key: null, question: asked(MINE), answer: 'Le falta decir qué pasa si el pedido está vacío.', model: 'qwen', created_at: '2026-12-03T10:01:00Z' }] })
    expect(screen.getByText('Le falta decir qué pasa si el pedido está vacío.')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Que la vuelva a contrastar' })).toBeInTheDocument()
    expect(screen.queryByText(/explicación anterior/)).not.toBeInTheDocument()
  })

  it('avisa si la respuesta es sobre una explicación anterior', () => {
    panel({ questions: [{ id: 1, step_key: null, question: asked('Otra cosa.'), answer: 'Correcta.', model: 'qwen', created_at: '2026-12-03T10:01:00Z' }] })
    expect(screen.getByText(/Es sobre tu explicación anterior/)).toBeInTheDocument()
  })

  it('ignora las preguntas que no son el contraste', () => {
    panel({ questions: [{ id: 1, step_key: null, question: '¿Qué hace el servicio?', answer: 'Guarda pedidos.', model: 'qwen', created_at: '2026-12-03T10:01:00Z' }] })
    expect(screen.queryByText('Lo que dice el modelo')).not.toBeInTheDocument()
  })
})
