import { describe, expect, it } from 'vitest'

import { chapter, type Row, steps as build, storyline } from '@/test/fixtures'

import { linkOf, linkSummary } from './chapter-links'

/** Un guion con un capítulo por grupo de símbolos, en ese orden. */
function setup(rows: Row[], groups: string[][]) {
  const steps = build(rows)
  const index = (symbol: string) => steps.findIndex((step) => step.symbol === symbol)
  const story = storyline({ chapters: groups.map((symbols, at) => chapter({ title: `C${at + 1}`, steps: symbols.map(index) })) })
  const name = (step: { symbol: string | null }) => step.symbol ?? '?'
  return { steps, story, summary: (from: number, to: number, label = '') => linkSummary(steps, linkOf(steps, story, from, to, label), name) }
}

describe('linkOf', () => {
  it('prefiere, entre las llamadas directas, la que nombra la etiqueta del agente', () => {
    const { steps, story, summary } = setup(
      [
        ['main', 'function', 'flow', 'main.ts', ['DEFAULT_NOISE', 'Simulation.step']],
        ['DEFAULT_NOISE', 'variable', 'flow', 'sim.ts', []],
        ['Simulation.step', 'method', 'flow', 'sim.ts', []],
      ],
      [['main'], ['DEFAULT_NOISE', 'Simulation.step']],
    )
    expect(linkOf(steps, story, 0, 1).calls).toHaveLength(2)
    expect(summary(0, 1, 'el bucle llama a Simulation.step')).toBe('main → Simulation.step (+1)')
    // Sin etiqueta, antes un método que una constante.
    expect(summary(0, 1)).toBe('main → Simulation.step (+1)')
  })

  it('sin llamada directa, busca un camino por los pasos del capítulo de origen', () => {
    const { steps, story } = setup(
      [
        ['GameService.play', 'method', 'flow', 'GameService.java', ['GameService.narration']],
        ['GameService.narration', 'method', 'flow', 'GameService.java', ['LlmNarrator.narrate']],
        ['LlmNarrator.narrate', 'method', 'flow', 'LlmNarrator.java', []],
      ],
      [['GameService.play', 'GameService.narration'], ['LlmNarrator.narrate']],
    )
    // `narration` es del capítulo de origen y llama directamente: es una llamada directa.
    expect(linkOf(steps, story, 0, 1).calls).toEqual([[1, 2]])
  })

  it('prefiere las llamadas al revés de la configuración a un camino por otros capítulos', () => {
    const { steps, story } = setup(
      [
        ['LlmChatOptions.forTemperature', 'method', 'flow', 'Options.java', ['GameView.of']],
        ['GameView.of', 'method', 'flow', 'GameView.java', ['Dungeon.room']],
        ['Dungeon.room', 'method', 'flow', 'Dungeon.java', []],
        ['LlmAdventureWriter.LlmAdventureWriter', 'method', 'flow', 'Writer.java', ['LlmChatOptions.forTemperature']],
      ],
      [['LlmChatOptions.forTemperature'], ['Dungeon.room', 'LlmAdventureWriter.LlmAdventureWriter'], ['GameView.of']],
    )
    const link = linkOf(steps, story, 0, 1)
    expect(link.reverse).toBe(true)
    expect(link.calls).toEqual([[3, 0]])
    expect(link.path).toBeNull()
  })

  it('no toma por llamada que una clase implemente una interfaz', () => {
    const { steps, story } = setup(
      [
        ['Narrator', 'interface', 'flow', 'Narrator.java', []],
        ['Narrator.narrate', 'method', 'flow', 'Narrator.java', []],
        ['GameService.play', 'method', 'flow', 'GameService.java', ['GameService.narration']],
        ['LlmNarrator', 'class', 'flow', 'LlmNarrator.java', ['Narrator']],
        ['LlmNarrator.narrate', 'method', 'flow', 'LlmNarrator.java', ['Narrator.narrate']],
        ['GameService.narration', 'method', 'flow', 'GameService.java', ['LlmNarrator.narrate']],
      ],
      [['Narrator', 'Narrator.narrate', 'GameService.play'], ['LlmNarrator', 'LlmNarrator.narrate'], ['GameService.narration']],
    )
    const link = linkOf(steps, story, 0, 1)
    expect(link.reverse).toBe(false)
    expect(link.calls).toEqual([])
    // El camino de verdad: play → narration (de otro capítulo) → LlmNarrator.narrate.
    expect(link.path).toEqual([2, 5, 4])
  })

  it('sin llamadas ni camino, no hay nada que enseñar', () => {
    const { steps, story, summary } = setup(
      [
        ['publish', 'function', 'flow', 'a.ts', []],
        ['consume', 'function', 'flow', 'b.ts', []],
      ],
      [['publish'], ['consume']],
    )
    expect(linkOf(steps, story, 0, 1)).toEqual({ calls: [], path: null, reverse: false })
    expect(summary(0, 1)).toBe('')
  })
})
