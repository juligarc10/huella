import { Brain, CircleHelp, Clock, FileCode2, Search } from 'lucide-react'
import { useMemo, useState } from 'react'
import { Link } from 'react-router'

import { EmptyState, Mono, PageHeader, Panel } from '@/components/bits'
import { classColor } from '@/components/review/class-mark'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { useKnowledge } from '@/lib/queries'

/** Los momentos de «Comprender», en orden, para el tiempo medio. */
const MOMENTS: [string, string][] = [
  ['orient', 'Orientar'],
  ['predict', 'Predecir'],
  ['walk', 'Recorrer'],
  ['investigate', 'Investigar'],
  ['check', 'Comprobar'],
  ['explain', 'Explicar y decidir'],
]

const day = (at: string) => at.slice(0, 10)

/**
 * Lo que conoces: el mapa de lo que has entendido de cada sistema, reunido de
 * todas tus revisiones. Las clases que revisaste (y cuántas veces), lo que te
 * dejó dudas, los términos que sabes y los que conviene repasar, y dónde se te
 * va el tiempo al revisar. Sirve para volver a un sistema y para que alguien
 * nuevo vea por dónde empezar.
 */
export function KnowledgePage() {
  const { data, isPending, isError, error } = useKnowledge()
  const [query, setQuery] = useState('')
  const repos = useMemo(() => {
    const wanted = query.trim().toLowerCase()
    const grouped = new Map<string, Map<string, { class: string; reviews: number; last: string; path: string }[]>>()
    for (const item of data?.classes ?? []) {
      if (wanted && !`${item.class} ${item.file} ${item.repo ?? ''}`.toLowerCase().includes(wanted)) continue
      const repo = item.repo?.split('/').pop() ?? 'Sin repositorio'
      const files = grouped.get(repo) ?? new Map()
      files.set(item.file, [...(files.get(item.file) ?? []), item])
      grouped.set(repo, files)
    }
    return [...grouped.entries()].sort((a, b) => b[1].size - a[1].size)
  }, [data, query])

  if (isPending) return <Skeleton className="h-96 rounded-2xl" />
  if (isError) return <EmptyState icon={<Brain className="size-8" />} title="No se pudo cargar">{error.message}</EmptyState>

  const shaky = data.terms.filter((term) => term.missed > term.known)
  const known = data.terms.filter((term) => term.known >= term.missed && term.known > 0)
  const timed = MOMENTS.filter(([id]) => data.times[id])
  return (
    <>
      <PageHeader
        title="Lo que conoces"
        description="Lo que has entendido de cada sistema, reunido de tus revisiones: las clases que revisaste, lo que te dejó dudas y los términos. Para volver a un sistema sabiendo por dónde ibas, o para enseñar a alguien nuevo por dónde empezar."
      />
      {data.classes.length === 0 && data.terms.length === 0 ? (
        <EmptyState icon={<Brain className="size-8" />} title="Todavía no hay nada">
          Se llena al revisar: lo que apruebas o dices entender en «Comprender» queda aquí.
        </EmptyState>
      ) : (
        <div className="flex flex-col gap-6">
          {data.doubts.length > 0 && (
            <Panel className="flex flex-col gap-2">
              <h2 className="flex items-center gap-2 text-sm font-semibold">
                <CircleHelp className="size-4 text-warn" aria-hidden="true" /> Te quedaron dudas
              </h2>
              <ul className="flex flex-col gap-1 text-sm">
                {data.doubts.slice(0, 12).map((doubt) => (
                  <li key={`${doubt.review}${doubt.path}${doubt.symbol}`} className="flex flex-wrap items-baseline gap-x-2">
                    <Link to={`/codigo?path=${encodeURIComponent(doubt.path)}`} className="font-mono hover:underline">
                      {doubt.symbol ?? doubt.path.split('/').pop()}
                    </Link>
                    <span className="text-xs text-muted-foreground">
                      {doubt.path.split('/').slice(-2).join('/')} · {day(doubt.at)}
                    </span>
                  </li>
                ))}
              </ul>
            </Panel>
          )}

          {data.classes.length > 0 && (
            <section className="flex flex-col gap-3" aria-label="Lo que has revisado">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <h2 className="text-lg font-semibold">Lo que has revisado</h2>
                <label className="relative w-72 max-w-full">
                  <Search className="absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
                  <Input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Clase, fichero o repositorio" className="pl-8" aria-label="Buscar" />
                </label>
              </div>
              {repos.map(([repo, files]) => (
                <Panel key={repo} className="flex flex-col gap-3">
                  <h3 className="flex items-baseline gap-2 font-semibold">
                    {repo}
                    <span className="text-xs font-normal text-muted-foreground">{files.size} ficheros</span>
                  </h3>
                  <ul className="flex flex-col gap-2">
                    {[...files.entries()].map(([file, items]) => (
                      <li key={file} className="flex flex-col gap-1">
                        <Link to={`/codigo?path=${encodeURIComponent(items[0].path)}`} className="flex items-center gap-1.5 text-xs text-muted-foreground hover:text-foreground">
                          <FileCode2 className="size-3.5" aria-hidden="true" />
                          <Mono>{file}</Mono>
                        </Link>
                        <span className="flex flex-wrap gap-1.5">
                          {items.map((item) => (
                            <span
                              key={item.class}
                              className="rounded-md px-1.5 py-0.5 font-mono text-xs"
                              style={{ backgroundColor: classColor(item.class, 0.14), boxShadow: `inset 3px 0 0 ${classColor(item.class)}` }}
                              title={`En ${item.reviews} ${item.reviews === 1 ? 'revisión' : 'revisiones'}; la última, ${day(item.last)}`}
                            >
                              {item.class}
                              {item.reviews > 1 && <span className="ml-1 font-sans text-muted-foreground">×{item.reviews}</span>}
                            </span>
                          ))}
                        </span>
                      </li>
                    ))}
                  </ul>
                </Panel>
              ))}
            </section>
          )}

          {data.terms.length > 0 && (
            <div className="grid gap-4 md:grid-cols-2">
              <Panel className="flex flex-col gap-2">
                <h2 className="text-sm font-semibold">Términos por repasar</h2>
                {shaky.length === 0 ? (
                  <p className="text-sm text-muted-foreground">Ninguno: los que viste, los sabes.</p>
                ) : (
                  <dl className="flex flex-col gap-1.5 text-sm">
                    {shaky.map((term) => (
                      <div key={term.term}>
                        <dt className="font-semibold">{term.term}</dt>
                        <dd className="text-muted-foreground">{term.meaning}</dd>
                      </div>
                    ))}
                  </dl>
                )}
              </Panel>
              <Panel className="flex flex-col gap-2">
                <h2 className="text-sm font-semibold">Términos que sabes</h2>
                <p className="flex flex-wrap gap-1.5 text-sm">
                  {known.map((term) => (
                    <abbr key={term.term} title={term.meaning} className="rounded-md bg-muted px-1.5 py-0.5 no-underline">
                      {term.term}
                    </abbr>
                  ))}
                </p>
              </Panel>
            </div>
          )}

          {timed.length > 0 && (
            <Panel className="flex flex-col gap-2">
              <h2 className="flex items-center gap-2 text-sm font-semibold">
                <Clock className="size-4 text-muted-foreground" aria-hidden="true" /> Tu tiempo medio por momento
              </h2>
              <p className="text-sm text-muted-foreground">
                Medido en local al revisar en «Comprender». Si un momento se lleva casi todo el tiempo, es el que más cuesta (o el que menos
                ayuda).
              </p>
              <ul className="flex flex-wrap gap-x-5 gap-y-1 text-sm">
                {timed.map(([id, label]) => (
                  <li key={id}>
                    {label}: <strong>{Math.max(1, Math.round(data.times[id].seconds / data.times[id].reviews / 60))} min</strong>
                  </li>
                ))}
              </ul>
            </Panel>
          )}
        </div>
      )}
    </>
  )
}
