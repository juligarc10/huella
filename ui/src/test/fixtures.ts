import type { ReviewPolicy, ReviewResult, ReviewStep, StoryChapter, Storyline } from '@/lib/api'

/**
 * Datos de prueba: una revisión con lo mínimo que se pinta, y cada test pone lo que
 * le importa. Un paso se describe como [símbolo, tipo, rol, fichero, llamadas por
 * símbolo], que es lo que usan los flujos y el mapa.
 */
export type Row = [symbol: string, kind: string, role: 'flow' | 'test' | 'other', path: string, calls: string[]]

export function steps(rows: Row[]): ReviewStep[] {
  const at = new Map(rows.map(([symbol], index) => [symbol, index]))
  return rows.map(([symbol, kind, role, path, calls], index) => step({ index, symbol, kind, role, path, display_path: path, calls: calls.map((name) => at.get(name) as number) }))
}

export function step(partial: Partial<ReviewStep> & { index: number }): ReviewStep {
  // Sin `as`: si `ReviewStep` gana un campo obligatorio, esto deja de compilar en vez de fallar en un test.
  return {
    key: `k${partial.index}`,
    hash: `h${partial.index}`,
    reviewed: false,
    verdict: null,
    turn: null,
    role: 'flow',
    depth: 0,
    symbol: null,
    kind: 'function',
    path: 'a.ts',
    display_path: 'a.ts',
    line: 1,
    added: 1,
    removed: 0,
    calls: [],
    sources: [],
    lines: [],
    evidence: { available: false, looked_at: [], reasoning: [], plan: null, checks: [], discarded: [] },
    triage: { level: 'acknowledge', findings: [] },
    guide: null,
    declared: [],
    ...partial,
  }
}

export function chapter(partial: Partial<StoryChapter> & { title: string }): StoryChapter {
  return {
    kind: 'logic',
    intent: '',
    narration: '',
    requirements: [],
    steps: [],
    look_at: [],
    questions: [],
    checks: [],
    blocks: [],
    ideas: [],
    unnarrated: false,
    ...partial,
  }
}

export function storyline(partial: Partial<Storyline> = {}): Storyline {
  return {
    source: 'declared',
    model: null,
    recorded_at: null,
    summary: 'Resumen de la tarea',
    before: '',
    after: '',
    example: null,
    problem: '',
    impact: '',
    solution: '',
    scenarios: [],
    blocks: [],
    concepts: [],
    context: [],
    requirements: [],
    chapters: [],
    flow: [],
    unverified: [],
    outside: [],
    risks: [],
    kind: 'feature',
    template: { symptom: '', root_cause: '', reproduction: null, elsewhere: '', invariant: '', moves: [], data: '', rollback: '' },
    examples: [],
    stale: false,
    ...partial,
  }
}

export function review(partial: Partial<ReviewResult> = {}): ReviewResult {
  return {
    session: 'task:TEST-1',
    project: null,
    editor: 'vscode',
    turns: [],
    steps: [],
    attention: [],
    unreconstructable: 0,
    status: 'in_review',
    comments: [],
    questions: [],
    asking: [],
    follow_ups: [],
    hints: [],
    ask_model: '',
    ask_problem: null,
    ask_thinking: { available: false, default: null },
    coverage: {},
    covering: null,
    narrations: {},
    // Las 13 etiquetas de la política no las mira ningún test: se usa la de por defecto.
    policy: { preset: 'balanced', source: null, levels: {} as ReviewPolicy['levels'], default: 'acknowledge', error: null },
    comprehension: { must: { total: 0, done: 0 }, acknowledge: { total: 0, done: 0 }, skip: { total: 0, done: 0 } },
    code_asking: [],
    guiding: null,
    storyline: storyline(),
    learning: null,
    walkthrough: null,
    ...partial,
  }
}
